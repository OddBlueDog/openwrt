// Home's widgets take a new reading one a frame (turns.ts), in the page's
// order, each only once however many readings come before its turn, and one
// that shows nothing of the reading isn't drawn again at all. One that's out
// of sight takes few of them, and the newest as it's scrolled to.
import { expect, test, vi } from 'vitest';
import { cleanup, render } from 'vitest-browser-react';
import { memo, type ReactElement } from 'react';
import { FAR_MS, inTurn, useInTurn, useNear } from '@/features/dashboard/turns';

const frame = (): Promise<number> => new Promise((done) => requestAnimationFrame(done));

test('one a frame, in the order they asked, and not one that has called it off', async () => {
  const ran: [string, number][] = [];
  const at = (name: string) => (): void => {
    ran.push([name, document.timeline.currentTime as number]);
  };
  inTurn(at('a'));
  const off = inTurn(at('b'));
  inTurn(at('c'));
  inTurn(at('d'));
  off();
  await vi.waitFor(() => {
    expect(ran.map(([name]) => name)).toEqual(['a', 'c', 'd']);
  });
  expect(new Set(ran.map(([, t]) => t)).size).toBe(3);
});

test('a reading reaches every widget, each in a frame of its own, drawing it once', async () => {
  const drawn: string[] = [];
  const Card = memo(function Card({ name, value }: { name: string; value: number }): ReactElement {
    drawn.push(`${name} ${String(value)}`);
    return (
      <p>
        {name} {value}
      </p>
    );
  });
  const Slot = ({ name, value }: { name: string; value: number }): ReactElement => <Card name={name} value={useInTurn(value)} />;
  const page = (value: number): ReactElement => (
    <>
      <Slot name="first" value={value} />
      <Slot name="second" value={value} />
      <Slot name="third" value={value} />
    </>
  );
  const screen = await render(page(1));
  // the first reading is simply there
  expect(drawn).toEqual(['first 1', 'second 1', 'third 1']);
  for (let i = 0; i < 6; i++) await frame();
  drawn.length = 0;
  await screen.rerender(page(2));
  await screen.rerender(page(3));
  await expect.element(screen.getByText('third 3')).toBeVisible();
  expect(drawn.filter((d) => d.endsWith('3'))).toEqual(['first 3', 'second 3', 'third 3']);
  await cleanup();
});

test('one out of sight takes a reading now and then, and the newest as it’s scrolled to', async () => {
  const Slot = ({ name, value }: { name: string; value: number }): ReactElement => {
    const { ref, near } = useNear();
    return (
      <p ref={ref} data-name={name}>
        {useInTurn(value, near)}
      </p>
    );
  };
  const page = (value: number): ReactElement => (
    <div>
      <Slot name="top" value={value} />
      <div style={{ height: '400vh' }} />
      <Slot name="foot" value={value} />
    </div>
  );
  const says = (name: string): string | undefined => document.querySelector(`[data-name="${name}"]`)?.textContent;
  const settled = async (): Promise<void> => {
    for (let i = 0; i < 6; i++) await frame();
  };
  const screen = await render(page(1));
  await settled();
  for (const value of [2, 3, 4]) {
    await screen.rerender(page(value));
    await settled();
    expect([says('top'), says('foot')]).toEqual([String(value), '1']);
  }
  // never long out of date: whoever searches the page, or has it read out, meets it unseen
  const now = performance.now.bind(performance);
  const later = vi.spyOn(performance, 'now').mockImplementation(() => now() + FAR_MS);
  await screen.rerender(page(5));
  await settled();
  expect(says('foot')).toBe('5');
  await screen.rerender(page(6));
  await settled();
  expect(says('foot')).toBe('5');
  // near enough to be seen next, it has the newest at once, without waiting for another
  document.querySelector('[data-name="foot"]')?.scrollIntoView();
  await vi.waitFor(() => {
    expect(says('foot')).toBe('6');
  });
  await screen.rerender(page(7));
  await settled();
  expect([says('top'), says('foot')]).toEqual(['6', '7']);
  later.mockRestore();
  window.scrollTo(0, 0);
  await cleanup();
});
