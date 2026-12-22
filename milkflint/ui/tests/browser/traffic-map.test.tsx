// Home's traffic map in a real browser, on the pretend router's busy
// household (eight devices on Wi-Fi, three on a cable): the busiest have
// rows, "N more" opens into every one and folds again, the keyboard lands on
// the first that came out, a band picks out its own devices, a device opens
// its panel, and can be renamed there; how full the line is, against Smart Queue's limit or a speed
// typed in the sheet, which the router keeps; how far away the internet is,
// the processor, how long traffic waits and what was slowed, with more to
// whoever points at them; Smart Queue off, no line speed, no internet, an
// access point, a phone, and reduced motion.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { focusManager } from '@tanstack/react-query';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { TooltipProvider } from '@/components/ui/tooltip';
import { HomeGrid } from '@/features/dashboard/home-grid';
import type { Dashboard } from '@/features/dashboard/use-dashboard';
import type * as Ubus from '@/lib/ubus';
import type { Live } from '@/features/network-quality/live';
import type { Live as Polled } from '@/lib/query/use-live';
import { dashboard, live, type Scenario } from './fixtures';
import { renderWithProviders } from './render';
import { growth, lineSpeed, usageHistory } from './router';

const pretend = vi.hoisted(() => ({
  /** the router doesn't keep a line speed */
  refuse: false,
  /** nothing on a cable has a connection through the router, or the router can't say */
  connections: 'some',
  /** the list of devices can't be read */
  noDevices: false,
  /** what the router calls the TV once a save has renamed it */
  tv: undefined as string | undefined,
  /** a save waits for this */
  hold: undefined as Promise<void> | undefined,
  /** the uci writes a save made */
  writes: [] as { method: string; params: Record<string, unknown> }[],
}));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  const { milkflintSchemas } = await import('@/lib/ubus-schema.generated');
  return {
    ...real,
    exec: async (object: string, method: string, params: Record<string, unknown> = {}) => {
      if (object === 'uci' && method !== 'revert') pretend.writes.push({ method, params });
      await pretend.hold;
    },
    call: async (
      object: string,
      method: string,
      params: Record<string, unknown>,
      schema?: { parse: (v: unknown) => unknown },
    ) => {
      const { answer } = await import('./router');
      const what = `${object} ${method}`;
      const cables = what === 'milkflint.connections list' ? pretend.connections : 'some';
      const raw =
        cables === 'fails' || (pretend.noDevices && what === 'uci get' && params['config'] === 'dhcp')
          ? undefined
          : what === 'uci changes'
            ? { changes: {} }
            : pretend.refuse && what === 'milkflint.line set'
              ? { error: 'read-only' }
              : answer(cables === 'none' ? 'quiet' : 'busy', object, method, params);
      if (raw === undefined) throw new real.UbusError(object, method, real.UbusStatus.methodNotFound);
      if (what === 'uci get' && params['config'] === 'dhcp' && pretend.tv !== undefined)
        return JSON.parse(JSON.stringify(raw).replaceAll('lounge-apple-tv-4k', pretend.tv)) as unknown;
      if (schema !== undefined) return schema.parse(raw);
      const own = (milkflintSchemas as Record<string, Record<string, { reply: { parse: (v: unknown) => unknown } }>>)[object];
      return own?.[method]?.reply.parse(raw) ?? raw;
    },
  };
});

beforeEach(() => {
  window.location.hash = '#/';
});
afterEach(async () => {
  await cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  lineSpeed.kept = {};
  pretend.refuse = false;
  pretend.connections = 'some';
  pretend.noDevices = false;
  pretend.tv = undefined;
  pretend.hold = undefined;
  pretend.writes = [];
  usageHistory.on = false;
  growth.on = false;
  growth.n = 0;
});

/** The household with this much going over the internet now. */
function household(s: Scenario, down: number, up: number, over: Partial<Dashboard> = {}): Dashboard {
  const d = dashboard(s);
  const last = d.history.at(-1);
  if (last === undefined) throw new Error('no history');
  return { ...d, history: [...d.history.slice(0, -1), { ...last, wanDown: down, wanUp: up }], ...over };
}

/** The next reading, with this many more packets turned back each way. */
function slowedSince(d: Dashboard, packets: number): Dashboard {
  const last = d.history.at(-1);
  if (last === undefined) throw new Error('no history');
  return {
    ...d,
    history: [...d.history, { ...last, t: last.t + 2 }],
    cake: d.cake.map((c) => ({ ...c, drops: c.drops + packets })),
  };
}

type Screen = Awaited<ReturnType<typeof renderWithProviders>>;

interface Options {
  width?: string;
  ap?: boolean;
  pings?: Polled<Live>;
}
const home = (d: Dashboard, { width = '70rem', ap = false, pings = live('busy') }: Options = {}) => (
  <TooltipProvider>
    <div style={{ width }}>
      <HomeGrid layout={[{ key: 'traffic-map', id: 'traffic-map', size: { w: 4, h: 2 } }]} data={{ d, live: pings, ap }} />
    </div>
  </TooltipProvider>
);

async function draw(d: Dashboard, opts: Options = {}): Promise<Screen> {
  const screen = await renderWithProviders(home(d, opts));
  await expect.element(screen.getByRole('list', { name: 'Devices' })).toBeVisible();
  return screen;
}

const list = (): HTMLElement => {
  const el = document.querySelector<HTMLElement>('ul[aria-label="Devices"]');
  if (el === null) throw new Error('no list');
  return el;
};
/** A device that can be read and pressed. */
const ROW = 'li:not([inert]) :is(a, button[aria-haspopup])';
/** Those, in order. */
const shown = (): string[] =>
  [...list().querySelectorAll<HTMLElement>(ROW)].map((a) => a.querySelector('.truncate')?.textContent ?? '');
const more = (): HTMLElement | null => list().querySelector<HTMLElement>('li:not([inert]) button[aria-expanded]');
/** Where a row is, and how much of it shows. */
const row = (el: Element | null | undefined): { top: number; light: number } => {
  const li = el?.closest('li');
  if (li === null || li === undefined) throw new Error('no row');
  return { top: li.getBoundingClientRect().top, light: Number(getComputedStyle(li).opacity) };
};

test('the busiest have rows; "N more" opens into every device, in place, and folds again', async () => {
  const screen = await draw(household('busy', 250e6, 5e6));
  // eight on Wi-Fi, and the three the connections find on a cable
  await expect.element(screen.getByRole('button', { name: /^5 more/ })).toBeVisible();
  expect(shown()).toHaveLength(6);
  expect(shown()[0]).toBe('lounge-apple-tv-4k');
  await expect.element(screen.getByRole('radio', { name: 'All 11' })).toBeVisible();

  await screen.getByRole('button', { name: /^5 more/ }).click();
  await expect.element(screen.getByRole('radio', { name: 'All 11' })).toBeChecked();
  expect(more()).toBeNull();
  expect(shown()).toHaveLength(11);
  // each slides to a place of its own, all the way in
  await vi.waitFor(() => {
    const rows = [...list().querySelectorAll(ROW)].map(row);
    expect(rows.every((r) => r.light === 1)).toBe(true);
    const tops = rows.map((r) => r.top);
    for (const [i, top] of tops.entries()) if (i > 0) expect(top - (tops[i - 1] ?? 0)).toBeGreaterThan(29);
  });
  // "N more" never says "0 more" on its way out
  expect(list().textContent).toContain('5 more');

  await screen.getByRole('radio', { name: 'Busiest' }).click();
  await expect.element(screen.getByRole('button', { name: /^5 more/ })).toBeVisible();
  expect(shown()).toHaveLength(6);
});

test('opened from the keyboard, the focus goes to the first device that came out', async () => {
  const screen = await draw(household('busy', 250e6, 5e6));
  await expect.element(screen.getByRole('button', { name: /^5 more/ })).toBeVisible();
  const before = shown();
  more()?.focus();
  await userEvent.keyboard('{Enter}');
  await vi.waitFor(() => {
    expect(document.activeElement?.closest('ul')).toBe(list());
  });
  expect(before).not.toContain(document.activeElement?.querySelector('.truncate')?.textContent);
});

/** Where the stage puts the streams' ends isn't in the page; how far the list is scrolled, and its marks, are. */
const scroller = (): HTMLElement => {
  const el = list().parentElement;
  if (el === null) throw new Error('no scroller');
  return el;
};
/** Many devices on 5 GHz and a few on 2.4, all moving a little. */
function crowd(n: number, over: Partial<Dashboard> = {}): Dashboard {
  const d = household('busy', 250e6, 5e6);
  const [one] = d.clients;
  if (one === undefined) throw new Error('no devices');
  return {
    ...d,
    clients: Array.from({ length: n }, (_, i) => ({
      ...one,
      mac: `5c:e9:1e:00:01:${i.toString(16).padStart(2, '0')}`,
      name: `device-${String(i)}`,
      band: i % 5 === 0 ? '2.4 GHz' : '5 GHz',
      down: (n - i) * 1e6,
      up: 1e5,
    })),
    ...over,
  };
}

test('a list that was scrolled and stops scrolling: the streams go to its rows, not to where they were', async () => {
  // drawn on the page, as where a browser has no workers: a worker's drawing can't be watched from here
  vi.stubGlobal('Worker', undefined);
  // a stream is a line that's kept while it stays where it is, and drawn every frame: where each line ends, and which are drawn
  const lineTo = vi.spyOn(Path2D.prototype, 'lineTo');
  const drawn = vi.spyOn(CanvasRenderingContext2D.prototype, 'stroke');
  const screen = await draw(crowd(40));
  await screen.getByRole('radio', { name: /^All/ }).click();
  await vi.waitFor(() => {
    expect(scroller().scrollHeight).toBeGreaterThan(scroller().clientHeight + 300);
  });
  scroller().scrollTop = 300;
  await vi.waitFor(() => {
    expect(scroller().hasAttribute('data-scrolled')).toBe(true);
  });
  await screen.getByRole('radio', { name: 'Busiest' }).click();
  await expect.element(screen.getByRole('button', { name: /more/ })).toBeVisible();
  expect(scroller().scrollTop).toBe(0);
  expect(scroller().hasAttribute('data-scrolled')).toBe(false);
  await vi.waitFor(() => {
    drawn.mockClear();
    const map = list().closest('div.relative')?.getBoundingClientRect() ?? new DOMRect();
    const edge = list().getBoundingClientRect().left - map.left;
    const rows = [...list().querySelectorAll('li:not([inert])')].map((li) => {
      const r = li.getBoundingClientRect();
      return r.top + r.height / 2 - map.top;
    });
    return new Promise<void>((done, fail) => {
      requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          const last = new Map(lineTo.mock.contexts.map((path, i) => [path, lineTo.mock.calls[i]]));
          const ends = drawn.mock.calls
            .map(([path]) => last.get(path))
            .flatMap((end) => (end !== undefined && Math.abs(end[0] - edge) < 6 ? [end[1]] : []));
          try {
            expect(rows.length).toBeGreaterThan(3);
            // each row has its two ways, a little over its middle and under it
            for (const y of rows) {
              expect(Math.min(...ends.map((e) => Math.abs(e - (y - 8))))).toBeLessThan(3);
              expect(Math.min(...ends.map((e) => Math.abs(e - (y + 8))))).toBeLessThan(3);
            }
            expect(Math.min(...ends)).toBeGreaterThan(0);
            done();
          } catch (e) {
            fail(e instanceof Error ? e : new Error(String(e)));
          }
        });
      });
    });
  });
});

/** Four devices, the last of them gone; device-2 at `down`. */
const without = (d: Dashboard, down: number): Dashboard => ({
  ...d,
  clients: d.clients.filter((c) => c.name !== 'device-3').map((c) => (c.name === 'device-2' ? { ...c, down } : c)),
});
const fives = (): string[] => shown().filter((n) => n === 'device-1' || n === 'device-2');

test.each(['pointer', 'keyboard'])('a device that leaves with the %s on it doesn’t leave the order held', async (by) => {
  const d = crowd(4);
  const screen = await draw(d);
  const last = screen.getByRole('button', { name: /^device-3/ });
  await vi.waitFor(() => {
    expect(row(last.element()).light).toBe(1);
  });
  if (by === 'pointer') await last.hover();
  else {
    // (the pointer is still where the last test left it: on a row, it would hold the order itself)
    await screen.getByText('Traffic map').hover();
    await userEvent.keyboard('{Tab}');
    (last.element() as HTMLElement).focus();
  }
  // held while it's there: the list doesn't move under a pointer
  const busier = { ...d, clients: d.clients.map((c) => (c.name === 'device-2' ? { ...c, down: 400e6 } : c)) };
  await screen.rerender(home(busier));
  await expect.element(screen.getByRole('button', { name: /^device-2.*400 Mbit/ })).toBeVisible();
  expect(fives()).toEqual(['device-1', 'device-2']);
  await screen.rerender(home(without(d, 400e6)));
  await expect.element(last).not.toBeInTheDocument();
  await screen.rerender(home(without(d, 401e6)));
  await vi.waitFor(() => {
    expect(fives()).toEqual(['device-2', 'device-1']);
  });
});

test('a tap leaves the focus on what it pressed, and that alone holds nothing', async () => {
  const d = crowd(4);
  const screen = await draw(d);
  const pressed = screen.getByRole('button', { name: /^device-1/ }).element() as HTMLElement;
  // what a tap's focus says of itself
  vi.spyOn(pressed, 'matches').mockReturnValue(false);
  pressed.focus();
  await screen.rerender(home(without(d, 400e6)));
  await screen.rerender(home(without(d, 401e6)));
  await vi.waitFor(() => {
    expect(fives()).toEqual(['device-2', 'device-1']);
  });
  expect(document.activeElement).toBe(pressed);
});

test('opened from the keyboard with more than fit, the device in focus is in sight', async () => {
  const d = crowd(40);
  // the first to come out is on 2.4 GHz: after every one of 5 GHz's
  const screen = await draw({ ...d, clients: d.clients.map((c) => (c.name === 'device-6' ? { ...c, band: '2.4 GHz' } : c)) });
  await expect.element(screen.getByRole('button', { name: /more/ })).toBeVisible();
  more()?.focus();
  await userEvent.keyboard('{Enter}');
  await vi.waitFor(() => {
    const at = document.activeElement?.getBoundingClientRect();
    const box = scroller().getBoundingClientRect();
    expect(document.activeElement?.closest('ul')).toBe(list());
    expect(at?.top ?? 0).toBeGreaterThanOrEqual(box.top);
    expect(at?.bottom ?? Infinity).toBeLessThanOrEqual(box.bottom);
  });
});

test('the empty list agrees with the Ethernet box', async () => {
  const none = household('busy', 250e6, 5e6, { clients: [] });
  pretend.connections = 'none';
  const idle = await draw(none);
  await expect.element(idle.getByRole('button', { name: /^Ethernet 2 devices.*Idle/ })).toBeVisible();
  await expect.element(idle.getByText('No device on Ethernet is using the router right now.')).toBeVisible();
  await idle.getByRole('button', { name: /^5 GHz/ }).click();
  await expect.element(idle.getByText('No devices on 5 GHz right now.')).toBeVisible();
  await cleanup();
  pretend.connections = 'fails';
  const failed = await draw(none);
  await expect.element(failed.getByText('Traffic from devices on Ethernet isn’t measured.')).toBeVisible();
});

test('a band shows only its devices, and all of them again', async () => {
  const screen = await draw(household('busy', 250e6, 5e6));
  const band = screen.getByRole('button', { name: /^2\.4 GHz/ });
  await band.click();
  await expect.element(band).toHaveAttribute('aria-pressed', 'true');
  expect(shown()).toEqual(['Unnamed device', 'kitchen-echo-show-8']);
  expect(more()).toBeNull();
  await band.click();
  await expect.element(band).toHaveAttribute('aria-pressed', 'false');
  expect(shown()).toHaveLength(6);
});

test('both speeds everywhere: a band, a device, its line in the whole list, and on a phone', async () => {
  const screen = await draw(household('busy', 250e6, 5e6));
  const both = /down +[\d.]+ Mbit\/sup +[\d.]+ Mbit\/s$/;
  expect(screen.getByRole('button', { name: /^5 GHz/ }).element().textContent).toMatch(both);
  const tv = (s: Screen): Element => s.getByRole('button', { name: /^lounge-apple-tv-4k/ }).element();
  expect(tv(screen).textContent).toMatch(both);
  await screen.getByRole('radio', { name: 'All 11' }).click();
  // one unit for the two of them on one line
  const once = /down +412up +31 Mbit\/s$/;
  await vi.waitFor(() => {
    expect(tv(screen).textContent).toMatch(once);
  });
  await cleanup();
  for (const width of ['20rem', '22rem']) {
    const phone = await draw(household('busy', 250e6, 5e6), { width });
    expect(tv(phone).textContent).toMatch(/5 GHzdown +412up +31 Mbit\/s$/);
    // all of it in the row, not cut off
    for (const a of list().querySelectorAll(ROW)) {
      const box = a.getBoundingClientRect();
      for (const r of a.querySelectorAll('.whitespace-nowrap')) expect(r.getBoundingClientRect().right).toBeLessThan(box.right);
    }
    await cleanup();
  }
});

test('devices on a cable: their traffic by their connections, a box and a stream of their own, and on their own when picked', async () => {
  growth.on = true;
  const screen = await draw(household('busy', 250e6, 5e6));
  const cable = screen.getByRole('button', { name: /^Ethernet/ });
  // two answers make a rate: 1 MB each way between them
  await vi.waitFor(
    () => {
      expect(cable.element().textContent).toMatch(/[\d.]+ Mbit\/s/);
    },
    // well before the 10 s the readings after that are apart
    { timeout: 5000 },
  );
  expect(cable.element().textContent).toMatch(/3 devicesdown +[\d.]+ Mbit\/sup +[\d.]+ Mbit\/s$/);
  await cable.click();
  expect(shown()).toHaveLength(3);
  expect(shown()[0]).toBe('studio-mac');
  await expect.element(screen.getByRole('button', { name: /^studio-mac.*Mbit\/s/ })).toBeVisible();
});

test('a cable with nothing going through the router is idle; one that isn’t measured says so, and never measures on', async () => {
  const cable = (screen: Screen): Element => screen.getByRole('button', { name: /^Ethernet/ }).element();
  pretend.connections = 'none';
  const idle = await draw(household('busy', 250e6, 5e6));
  await vi.waitFor(() => {
    expect(cable(idle).textContent).toMatch(/2 devices.*Idle$/);
  });
  await cleanup();
  pretend.connections = 'fails';
  const failed = await draw(household('busy', 250e6, 5e6));
  await vi.waitFor(() => {
    expect(cable(failed).textContent).toMatch(/Traffic not measured$/);
  });
  await cleanup();
  // an access point doesn't see what its wired devices do
  const ap = await draw(dashboard('ap'), { ap: true });
  expect(cable(ap).textContent).toMatch(/1 device.*Traffic not measured$/);
});

test('wired traffic is what’s moving now: not an hour’s average after the tab was hidden, nor the last figure once the router stops answering', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'] });
  try {
    growth.on = true;
    const pass = (ms: number): Promise<unknown> => vi.advanceTimersByTimeAsync(ms);
    const drawn = renderWithProviders(home(household('busy', 250e6, 5e6)));
    await pass(200);
    const screen = await drawn;
    // (waiting moves the clock on 50 ms a time)
    const says = (what: RegExp): Promise<void> =>
      vi.waitFor(() => {
        expect(screen.getByRole('button', { name: /^Ethernet/ }).element().textContent).toMatch(what);
      }, 5000);
    await says(/Mbit\/s/);

    focusManager.setFocused(false);
    await pass(3_600_000);
    focusManager.setFocused(true);
    await says(/Measuring…$/);
    await says(/Mbit\/s/);

    // one reading missed, then two
    pretend.connections = 'fails';
    await pass(10_000);
    for (let i = 0; i < 10; i++) await says(/Mbit\/s/);
    await pass(10_000);
    await says(/Traffic not measured$/);
    pretend.connections = 'some';
    await pass(13_000);
    await says(/Mbit\/s/);
  } finally {
    focusManager.setFocused(undefined);
    vi.useRealTimers();
  }
  // (its clock is moved on in steps, seven seconds of them on a quiet computer)
}, 40_000);

test('the legend says what light traffic is, and what Smart Queue does with it', async () => {
  const screen = await draw(household('busy', 250e6, 5e6));
  const light = screen.getByRole('button', { name: 'Light traffic first' });
  await light.hover();
  await expect.element(screen.getByRole('tooltip')).toMatchTextContent(/as a call or a game does\. Smart Queue lets it past/);
});

test('a device opens its own panel here, with its last 24 hours; closed, the focus is back on its row', async () => {
  usageHistory.on = true;
  const screen = await draw(household('busy', 250e6, 5e6));
  const tv = screen.getByRole('button', { name: /^lounge-apple-tv-4k/ });
  await tv.click();
  const panel = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  await expect.element(panel).toBeVisible();
  await expect.element(panel.getByText('5c:e9:1e:00:00:a0')).toBeVisible();
  await expect.element(panel.getByRole('switch', { name: 'Always give it the same address' })).toBeVisible();
  await expect.element(panel.getByRole('heading', { name: 'Last 24 hours' })).toBeVisible();
  await expect.element(panel.getByRole('img', { name: /^Download and upload over the last 24 hours/ })).toBeVisible();
  expect(window.location.hash).toBe('#/');
  await panel.getByRole('button', { name: 'Cancel' }).click();
  await vi.waitFor(() => {
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(document.activeElement).toBe(tv.element());
  });
});

test('a device renamed from the map: the save is the one All devices makes, and Home says how it went', async () => {
  const screen = await draw(household('busy', 250e6, 5e6));
  await screen.getByRole('button', { name: /^lounge-apple-tv-4k/ }).click();
  const panel = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  await panel.getByLabelText('Name', { exact: true }).fill('telly');
  await panel.getByRole('button', { name: 'Save & apply' }).click();
  await expect.element(screen.getByText('Saved and applied')).toBeVisible();
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  const names = pretend.writes.flatMap((w) => {
    const values = w.params['values'] as Record<string, unknown> | undefined;
    return values?.['name'] === undefined ? [] : [[w.params['config'], values['name']]];
  });
  expect(names).toEqual([['dhcp', 'telly']]);
});

test('opened again while it’s being saved, the panel comes with what that save left, not with what was there before', async () => {
  const screen = await draw(household('busy', 250e6, 5e6));
  const tv = screen.getByRole('button', { name: /^lounge-apple-tv-4k/ });
  await tv.click();
  await screen.getByRole('dialog').getByLabelText('Name', { exact: true }).fill('telly');
  let saved = (): void => undefined;
  pretend.hold = new Promise((resolve) => {
    saved = resolve;
  });
  await screen.getByRole('button', { name: 'Save & apply' }).click();
  await tv.click();
  await expect.element(screen.getByText(/^Applying/)).toBeVisible();
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  pretend.tv = 'telly';
  saved();
  const panel = screen.getByRole('dialog', { name: 'telly' });
  await expect.element(panel.getByLabelText('Name', { exact: true })).toHaveValue('telly');
});

test('a panel whose device left the map gives the focus to the first one there', async () => {
  const d = household('busy', 250e6, 5e6);
  const screen = await draw(d);
  await screen.getByRole('button', { name: /^lounge-apple-tv-4k/ }).click();
  const panel = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  await expect.element(panel).toBeVisible();
  await screen.rerender(home({ ...d, clients: d.clients.filter((c) => c.name !== 'lounge-apple-tv-4k') }));
  await panel.getByRole('button', { name: 'Cancel' }).click();
  await vi.waitFor(() => {
    expect(document.activeElement).toBe(document.querySelector(ROW));
  });
});

test('a device the router doesn’t list any more says so; a list that can’t be read can be asked for again', async () => {
  const d = household('busy', 250e6, 5e6);
  const gone = d.clients.map((c) => (c.name === 'lounge-apple-tv-4k' ? { ...c, mac: '02:00:00:00:00:99' } : c));
  const screen = await draw({ ...d, clients: gone });
  await screen.getByRole('button', { name: /^lounge-apple-tv-4k/ }).click();
  const panel = screen.getByRole('dialog', { name: 'lounge-apple-tv-4k' });
  await expect.element(panel.getByText(/doesn’t list this device any more/)).toBeVisible();
  await cleanup();

  pretend.noDevices = true;
  const again = await draw(d);
  await again.getByRole('button', { name: /^lounge-apple-tv-4k/ }).click();
  const retry = again.getByRole('dialog').getByRole('button', { name: 'Try again' });
  await expect.element(retry).toBeVisible();
  pretend.noDevices = false;
  await retry.click();
  await expect.element(again.getByRole('dialog').getByText('5c:e9:1e:00:00:a0')).toBeVisible();
});

test('how full the line is: Smart Queue’s limit until a speed is typed, then that; emptied, Smart Queue’s again', async () => {
  const screen = await draw(household('busy', 250e6, 5e6));
  const down = screen.getByRole('button', { name: /^Download/ });
  await expect.element(down).toHaveTextContent('Download 250 of 500 Mbit/s. Change the line speed');
  await expect.element(screen.getByRole('button', { name: /^Upload/ })).toMatchTextContent(/^Upload\s*5 of 50 Mbit\/s\./);
  await expect.element(screen.getByText('Room to spare')).toBeVisible();

  await down.click();
  const sheet = screen.getByRole('dialog', { name: 'Line speed' });
  await expect.element(sheet).toBeVisible();
  const box = sheet.getByRole('textbox', { name: 'Download (Mbit/s)' });
  const save = sheet.getByRole('button', { name: 'Save' });
  await expect.element(box).toHaveAttribute('placeholder', '500');
  await expect.element(sheet.getByText('Empty: Smart Queue’s limit, 500 Mbit/s.')).toBeVisible();
  await expect.element(save).toBeDisabled();
  await box.fill('fast');
  await expect.element(save).toBeDisabled();
  await box.fill('1000');
  await save.click();
  await expect.element(down).toMatchTextContent(/^Download\s*0\.3 of 1 Gbit\/s\./);
  expect(lineSpeed.kept).toEqual({ down: 1_000_000 });
  await vi.waitFor(() => {
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  await down.click();
  await expect.element(box).toHaveValue('1000');
  await box.fill('');
  await userEvent.keyboard('{Enter}');
  await expect.element(down).toMatchTextContent(/^Download\s*250 of 500 Mbit\/s\./);
  expect(lineSpeed.kept).toEqual({});
});

test('a line speed the router doesn’t keep: the sheet stays, and says so', async () => {
  pretend.refuse = true;
  const screen = await draw(household('busy', 250e6, 5e6));
  await screen.getByRole('button', { name: /^Upload.*Change the line speed/ }).click();
  const sheet = screen.getByRole('dialog', { name: 'Line speed' });
  await sheet.getByRole('textbox', { name: 'Upload (Mbit/s)' }).fill('40');
  await sheet.getByRole('button', { name: 'Save' }).click();
  await expect.element(sheet.getByText(/The router didn’t save the line speed \(read-only\)/)).toBeVisible();
});

test('a full line says so, whose it mostly is, and what’s done about it; an upload that fills it says upload', async () => {
  const screen = await draw(household('busy', 480e6, 5e6));
  await expect.element(screen.getByText('Download is full')).toBeVisible();
  await expect.element(screen.getByText('Mostly lounge-apple-tv-4k. Devices take turns, light traffic first.')).toBeVisible();
  await screen.rerender(home(household('busy', 5e6, 45e6)));
  await expect.element(screen.getByText('Upload is nearly full')).toBeVisible();
});

/** Points at it, and gives the words that come up. */
async function pointAt(screen: Screen, role: 'link' | 'button', name: RegExp): Promise<string> {
  await screen.getByRole(role, { name }).hover();
  await expect.element(screen.getByRole('tooltip')).toBeInTheDocument();
  return screen.getByRole('tooltip').element().textContent;
}

test('the internet: how far away it is, and to whoever points at it, which server that is and how the last hour was', async () => {
  const screen = await draw(household('busy', 250e6, 5e6));
  const internet = screen.getByRole('link', { name: /^Internet/ });
  await expect.element(internet).toMatchTextContent(/^Internet\s*[\d.]+\sms away$/);
  await expect.element(internet).toHaveAttribute('href', expect.stringContaining('#/internet'));
  const more = await pointAt(screen, 'link', /^Internet/);
  expect(more).toContain('There and back to Cloudflare (1.1.1.1)');
  for (const what of ['Now', 'Usually', 'Slowest 5%', 'Slowest', 'Jitter', 'Lost', 'DNS lookup'])
    expect(more).toMatch(new RegExp(`${what}(under )?[\\d.]+(\\sms|%)`));
  await cleanup();

  // nothing measures it: it says what it knows, and where to turn that on
  const { data } = live('busy');
  if (data === undefined) throw new Error('no pings');
  const off = { ...live('busy'), data: { samples: [], status: { ...data.status, enabled: false } } };
  const quiet = await draw(household('busy', 250e6, 5e6), { pings: off });
  await expect.element(quiet.getByRole('link', { name: /^Internet/ })).toMatchTextContent(/^Internet\s*Online$/);
  expect(await pointAt(quiet, 'link', /^Internet/)).toContain('Turn on Network quality');
});

test('the processor, the wait and what was slowed: a figure each, and the parts of it on pointing', async () => {
  const d = household('busy', 480e6, 5e6);
  const screen = await draw(d);
  await expect.element(screen.getByRole('button', { name: /^Processor/ })).toHaveTextContent('Processor 23%');
  await expect.element(screen.getByRole('button', { name: /^Extra wait/ })).toHaveTextContent('Extra wait 1 ms');
  // one reading says nothing of the last ten seconds
  expect(screen.getByRole('button', { name: /^Slowed/ }).elements()).toHaveLength(0);
  expect(await pointAt(screen, 'button', /^Processor/)).toMatch(/Core 131%Core 292%Core 312%Core 48%/);
  await screen.rerender(home(slowedSince(d, 20)));
  await expect.element(screen.getByRole('button', { name: /^Slowed/ })).toHaveTextContent('Slowed, last 10 s 40');
});

test('Smart Queue off, on a line whose speed was typed: one queue, and the wait as the pings tell it', async () => {
  lineSpeed.kept = { down: 500_000 };
  const pings = live('busy');
  const { data } = pings;
  if (data === undefined) throw new Error('no pings');
  const late = data.samples.map((s, i) => ({ ...s, internet: i > data.samples.length - 4 ? 216 : 16 }));
  const screen = await draw(household('busy', 490e6, 5e6, { cake: [] }), {
    pings: { ...pings, data: { ...data, samples: late } },
  });
  await expect.element(screen.getByText('Download is full')).toBeVisible();
  await expect.element(screen.getByText(/Smart Queue is off: one queue for all\.$/)).toBeVisible();
  await expect.element(screen.getByRole('button', { name: /^Extra wait/ })).toHaveTextContent('Extra wait 200 ms');
  await expect.element(screen.getByRole('link', { name: /^Internet/ })).toMatchTextContent(/216\sms away$/);
  // nothing counts what's dropped
  expect(screen.getByRole('button', { name: /^Slowed/ }).elements()).toHaveLength(0);
});

test('without Smart Queue or a speed typed, it asks for one', async () => {
  const screen = await draw(household('busy', 250e6, 5e6, { cake: [] }));
  await screen.getByRole('button', { name: 'Set your line speed' }).click();
  await expect.element(screen.getByRole('dialog', { name: 'Line speed' })).toBeVisible();
});

test('with no internet it says so, and asks for no line speed', async () => {
  const screen = await draw(dashboard('quiet'));
  await expect.element(screen.getByRole('link', { name: /Internet.*Offline/ })).toBeVisible();
  await expect.element(screen.getByText('No internet')).toBeVisible();
  await expect.element(screen.getByText('No devices are online right now.')).toBeVisible();
  expect(screen.getByRole('button', { name: /line speed/ }).elements()).toHaveLength(0);
});

test('an access point: the main router in the internet’s place, and no line of its own', async () => {
  const screen = await draw(dashboard('ap'), { ap: true });
  await expect.element(screen.getByText('This access point')).toBeVisible();
  await expect.element(screen.getByText('3 devices on its Wi-Fi')).toBeVisible();
  expect(screen.getByRole('button', { name: /line speed/ }).elements()).toHaveLength(0);
  expect(shown()).toHaveLength(3);
});

test('on a phone: no boxes for the bands, each device says its own, and the card is as tall as its list', async () => {
  const screen = await draw(household('busy', 250e6, 5e6), { width: '22rem' });
  await expect.element(screen.getByRole('button', { name: /^5 more/ })).toBeVisible();
  expect(screen.getByRole('button', { name: /^2\.4 GHz/ }).elements()).toHaveLength(0);
  expect(list().querySelector(ROW)?.textContent).toContain('5 GHz');
  const height = (): number => list().getBoundingClientRect().height;
  const before = height();
  await screen.getByRole('radio', { name: 'All 11' }).click();
  await vi.waitFor(() => {
    expect(shown()).toHaveLength(11);
    const scroller = list().parentElement;
    expect(scroller?.scrollHeight).toBeLessThanOrEqual((scroller?.clientHeight ?? 0) + 1);
  });
  expect(height()).not.toBe(before);
});

test('on the narrowest phone: the figures end over the first device, and the line’s speeds aren’t cut off', async () => {
  const busy = household('busy', 450e6, 5e6);
  const screen = await draw(busy, { width: '17.9rem' });
  await screen.rerender(home(slowedSince(busy, 20), { width: '17.9rem' }));
  await expect.element(screen.getByRole('button', { name: /^Slowed/ })).toBeVisible();
  const first = list().querySelector(ROW)?.getBoundingClientRect().top ?? 0;
  for (const figure of [/^CPU/, /^Extra wait/, /^Slowed/])
    expect(screen.getByRole('button', { name: figure }).element().getBoundingClientRect().bottom).toBeLessThanOrEqual(first);
  for (const way of [/^Download/, /^Upload/]) {
    const label = screen.getByRole('button', { name: way });
    await expect.element(label).toMatchTextContent(/Mbit\/s of \d+/);
    for (const part of label.element().querySelectorAll('.truncate'))
      expect(part.scrollWidth).toBeLessThanOrEqual(part.clientWidth);
  }
});

/** How much of the map's canvas has something on it, 0 to 1. */
function painted(): number {
  const map = document.querySelector('canvas');
  const copy = new OffscreenCanvas(200, 100).getContext('2d', { willReadFrequently: true });
  if (map === null || copy === null) return 0;
  copy.drawImage(map, 0, 0, 200, 100);
  const { data } = copy.getImageData(0, 0, 200, 100);
  return data.filter((v, i) => i % 4 === 3 && v > 20).length / (200 * 100);
}

test('the picture is drawn by a worker, on the page where a browser has none, and there too when it can’t draw one', async () => {
  const Real = Worker;
  const made: string[] = [];
  const given = (kind: 'draws' | 'cannot'): typeof Worker =>
    class extends Real {
      constructor(url: string | URL, options?: WorkerOptions) {
        const cannot = URL.createObjectURL(new Blob([`onmessage = () => { postMessage('cannot'); }`]));
        super(kind === 'draws' ? url : cannot, kind === 'draws' ? options : undefined);
        made.push(kind);
      }
    };
  for (const [worker, says] of [
    [given('draws'), ['draws']],
    [undefined, []],
    [given('cannot'), ['cannot']],
  ] as const) {
    made.length = 0;
    vi.stubGlobal('Worker', worker);
    const screen = await draw(household('busy', 250e6, 5e6));
    await vi.waitFor(() => {
      expect(painted()).toBeGreaterThan(0.1);
      expect(getComputedStyle(document.querySelector('canvas') ?? document.body).opacity).toBe('1');
    });
    expect(made).toEqual(says);
    expect(document.querySelectorAll('canvas')).toHaveLength(1);
    await screen.unmount();
  }
});

test('a row glides to its new place by itself, along the way its stream takes', async () => {
  const d = crowd(4);
  const screen = await draw(d);
  const li = (screen.getByRole('button', { name: /^device-3/ }).element() as HTMLElement).closest('li');
  await vi.waitFor(() => {
    expect(li?.getAnimations()).toHaveLength(0);
  });
  await screen.rerender(home({ ...d, clients: d.clients.map((c) => (c.name === 'device-3' ? { ...c, down: 400e6 } : c)) }));
  await vi.waitFor(() => {
    expect(li?.getAnimations()).toHaveLength(1);
  });
  const [move] = li?.getAnimations() ?? [];
  const frames = move?.effect instanceof KeyframeEffect ? move.effect.getKeyframes() : [];
  // nothing in it the browser would need the page's thread for
  expect(new Set(frames.flatMap(Object.keys))).toEqual(new Set(['offset', 'computedOffset', 'easing', 'composite', 'transform']));
  // (its last hundredths of a pixel take a while)
  await vi.waitFor(
    () => {
      expect(li?.getAnimations()).toHaveLength(0);
    },
    { timeout: 4000 },
  );
  expect(shown()[0]).toBe('device-3');
});

test('with reduced motion nothing moves: each row is in its place at once, and no frame is asked for', async () => {
  const real = window.matchMedia.bind(window);
  vi.spyOn(window, 'matchMedia').mockImplementation((q) => {
    const list = real(q);
    if (q.includes('prefers-reduced-motion')) Object.defineProperty(list, 'matches', { value: true });
    return list;
  });
  const screen = await draw(household('busy', 250e6, 5e6));
  await expect.element(screen.getByRole('button', { name: /^5 more/ })).toBeVisible();
  // the readings are in: from here, what's asked for is the map's
  const frames = vi.spyOn(window, 'requestAnimationFrame');
  await screen.getByRole('button', { name: /^2\.4 GHz/ }).click();
  await expect.element(screen.getByRole('button', { name: /^2\.4 GHz/ })).toHaveAttribute('aria-pressed', 'true');
  const [first, second] = [...list().querySelectorAll(ROW)].map(row);
  expect([first?.light, second?.light]).toEqual([1, 1]);
  expect((second?.top ?? 0) - (first?.top ?? 0)).toBeGreaterThan(40);
  const map = document.querySelector('canvas');
  expect(map?.width).toBeGreaterThan(0);
  const asked = frames.mock.calls.length;
  await new Promise((r) => setTimeout(r, 300));
  // the map's loop would have asked for about 18 by now
  expect(frames.mock.calls.length - asked).toBeLessThan(6);
});
