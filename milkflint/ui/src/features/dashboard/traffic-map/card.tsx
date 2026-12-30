import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The traffic map: what's flowing now between the internet, the router and
// each device, both ways. The ball is the internet, the two tubes are the
// line, as full as it is, and the stone in the middle is the router: Smart
// Queue's lanes inside it, its processor's cores along its edges. What moves
// is the stage's (stage.ts), eased from reading to reading; the words, the
// figures and the links are ordinary elements over it, so everything it
// shows can be read, focused and pressed.
//
// The busiest devices have rows; the rest wait behind "N more", which opens
// into every one of them in place. Picking a band shows only its devices.
// Pressing a device opens its panel here, the same one All devices opens.
import { Link } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import {
  BellRingIcon,
  CctvIcon,
  ChevronDownIcon,
  EthernetPortIcon,
  Gamepad2Icon,
  HardDriveIcon,
  LaptopIcon,
  LightbulbIcon,
  type LucideIcon,
  MonitorIcon,
  MonitorSmartphoneIcon,
  PlugIcon,
  PrinterIcon,
  SmartphoneIcon,
  SpeakerIcon,
  TabletIcon,
  TvIcon,
  WatchIcon,
  WifiIcon,
} from 'lucide-react';
import {
  type FocusEvent,
  type PointerEvent,
  type ReactElement,
  type ReactNode,
  type RefCallback,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { Segmented } from '@/components/ui/segmented';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { formatBitrate, formatBitratePair, formatNumber } from '@/lib/format';
import type { Live as Polled } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { useTheme } from '@/lib/theme';
import { cn } from '@/lib/utils';
import { deviceLabel } from '../../clients/model';
import { lazyPart } from '../../lazy-page';
import type { Live } from '../../network-quality/live';
import { useWiredRates } from '../busy';
import { internetGlance } from '../glance';
import { busyDevices } from '../model';
import { dashboardQueries } from '../queries';
import type { Dashboard } from '../use-dashboard';
import { Dot, Widget, WidgetLink } from '../widget';
import { CoreWords, InkWay, InternetPlace, Legend, LineLabels, RouterWords } from './details';
import { type DeviceKind, deviceKind } from './device-kind';
import type { Leaf, Scene, Stream } from './engine';
import { addSlowed, awayFrom, coresAverage, LINE_FULL, lineWords, queueNow, type Slowed, slowedCount } from './figures';
import { type MapLayout, mapLayout, slotsFor } from './geometry';
import { LineSpeedSheet } from './line-speed';
import {
  type Branch,
  branchesOf,
  byBranch,
  CABLE,
  fullerWay,
  IDLE_BPS,
  lineCarries,
  lineLimits,
  type LineSpeed,
  lineUses,
  type MapDevice,
  mapDevices,
  mostlyBy,
  NO_ORDER,
  type Order,
  ringPart,
  sendersOf,
  settle,
  show,
  type Shown,
  streamWidth,
} from './model';
import { type Stage, trafficStage } from './stage';

const DeviceOpener = lazyPart(
  () => import('../../clients/device-opener'),
  (m) => m.DeviceOpener,
);

const KIND_ICON: Readonly<Record<DeviceKind, LucideIcon>> = {
  phone: SmartphoneIcon,
  tablet: TabletIcon,
  laptop: LaptopIcon,
  computer: MonitorIcon,
  tv: TvIcon,
  console: Gamepad2Icon,
  speaker: SpeakerIcon,
  printer: PrinterIcon,
  camera: CctvIcon,
  doorbell: BellRingIcon,
  watch: WatchIcon,
  light: LightbulbIcon,
  plug: PlugIcon,
  storage: HardDriveIcon,
};

/** Beside the list, in the card's own padding, px. */
const SCROLLBAR = 14;

/** "N more"'s row, apart from any device's. */
const MORE = 'more';

/** What stands on the map in the router's own stone: a band's place, a device's icon. */
const STONE =
  'grid shrink-0 place-items-center rounded-full bg-brand-stone bg-linear-to-b from-white/12 to-black/15 text-brand-milk inset-shadow-2xs inset-shadow-white/15';
/** A device's row: opaque, so the streams end at its edge. */
const PILL =
  'flex size-full items-center rounded-full bg-secondary text-left transition-colors duration-fast hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring';

/** Down and up now, both whenever anything's moving, or that nothing is; `pair` says their unit once, where there's little room. */
function Rates({ down, up, pair = false }: { down: number | undefined; up: number | undefined; pair?: boolean }): ReactElement {
  if (down === undefined && up === undefined) return <>{tx('dashboard', 'resp.measuring')}</>;
  const [d, u] = [down ?? 0, up ?? 0];
  if (d < IDLE_BPS && u < IDLE_BPS) return <>{tx('dashboard', 'card.idle')}</>;
  const p = pair ? formatBitratePair(d, u) : { down: formatBitrate(d), up: formatBitrate(u) };
  return (
    <>
      <span className="whitespace-nowrap">
        <InkWay dir="down" /> {p.down}
      </span>
      <span className="whitespace-nowrap">
        <InkWay dir="up" /> {p.up}
        {'unit' in p && ` ${p.unit}`}
      </span>
    </>
  );
}

/** A row narrower than this says the two speeds' unit once. */
const PAIR_W = 240;

/** The room the map has: its width, and its height unless it's a phone's (where it takes what it needs). */
function useRoom(): { ref: RefCallback<HTMLElement>; room: { width: number; height: number | undefined } | undefined } {
  const [room, setRoom] = useState<{ width: number; height: number | undefined }>();
  const ref = useCallback((el: HTMLElement | null) => {
    if (el === null) return undefined;
    const measure = (): void => {
      // Home's grid gives the height from two columns up (the class below sets this beside it)
      const given = getComputedStyle(el).getPropertyValue('--map-given').trim() === '1';
      const next = { width: el.clientWidth, height: given ? el.clientHeight : undefined };
      if (next.width === 0) return;
      setRoom((was) => (was?.width === next.width && was.height === next.height ? was : next));
    };
    measure();
    const o = new ResizeObserver(measure);
    o.observe(el);
    return () => {
      o.disconnect();
    };
  }, []);
  return { ref, room };
}

/** The devices in an order that holds still between readings, and doesn't move at all under the pointer. */
function useOrder(devices: readonly MapDevice[], held: boolean): Order {
  const [state, setState] = useState<{ devices: readonly MapDevice[] | undefined; order: Order }>({
    devices: undefined,
    order: NO_ORDER,
  });
  if (state.devices === devices) return state.order;
  const order = settle(state.order, devices, held);
  setState({ devices, order });
  return order;
}

/** What the pointer or the focus is on. */
type Over = { kind: 'device' | 'branch'; key: string } | { kind: 'more' } | undefined;

/** What's known of the devices on a cable while none of them has a row. */
type Cable = 'idle' | 'waiting' | 'unknown';
const CABLE_SAYS: Readonly<Record<Cable, string>> = {
  get idle(): string {
    return tx('dashboard', 'card.idle');
  },
  get waiting(): string {
    return tx('dashboard', 'resp.measuring');
  },
  get unknown(): string {
    return tx('dashboard', 'card.trafficNotMeasured');
  },
};
const CABLE_LIST: Readonly<Record<Cable, string>> = {
  get idle(): string {
    return tx('dashboard', 'card.noDeviceOnEthernetIsUsingThe');
  },
  get waiting(): string {
    return tx('dashboard', 'card.measuringTheDevicesOnEthernet');
  },
  get unknown(): string {
    return tx('dashboard', 'card.trafficFromDevicesOnEthernetIsntMeasured');
  },
};

/** What the empty list says, never at odds with the boxes beside it. */
function nobody(only: Branch | undefined, branches: readonly Branch[], cable: Cable): string {
  if (only?.wifi === true) return tx('dashboard', 'card.noDevicesOnRightNow', { label: only.label });
  return branches.some((b) => b.key === CABLE) ? CABLE_LIST[cable] : tx('dashboard', 'clientsCard.noDevicesAreOnlineRightNow');
}

/** What Smart Queue has turned back lately, reading by reading. */
function useSlowed(cake: Dashboard['cake'], t: number | undefined): number | undefined {
  const [slowed, setSlowed] = useState<Slowed>([]);
  const next = t === undefined ? slowed : addSlowed(slowed, t, cake);
  if (next !== slowed) setSlowed(next);
  return slowedCount(next);
}

/** Every stream on the map, for the devices that show and those behind "N more". */
function streamsOf(
  wide: boolean,
  branches: readonly Branch[],
  rows: readonly MapDevice[],
  hidden: readonly MapDevice[],
  /** Behind "N more", which has their streams. */
  folded: ReadonlySet<string>,
): { trunks: Stream[]; leaves: Leaf[]; moving: Pick<MapDevice, 'key' | 'down' | 'up'>[] } {
  const flow = (down: number | undefined, up: number | undefined): Pick<Stream, 'down' | 'up'> => ({
    down: streamWidth(down, !wide),
    up: streamWidth(up, !wide),
  });
  const sums = byBranch(hidden.filter((d) => folded.has(d.key)));
  const more = wide
    ? [...sums].map(([branch, sum]) => ({ key: `${MORE} ${branch}`, branch, ...sum }))
    : sums.size === 0
      ? []
      : [
          {
            key: MORE,
            branch: MORE,
            down: [...sums.values()].reduce((a, v) => a + v.down, 0),
            up: [...sums.values()].reduce((a, v) => a + v.up, 0),
          },
        ];
  return {
    trunks: wide ? branches.map((b) => ({ key: `to ${b.key}`, ...flow(b.down, b.up) })) : [],
    // in the rows' order, so streams side by side never cross; a folded device's has drained into "N more"'s
    leaves: [
      ...rows.map((d) => ({ key: d.key, branch: `to ${d.branch}`, row: d.key, ...flow(d.down, d.up) })),
      ...hidden.map((d) => ({ key: d.key, branch: `to ${d.branch}`, row: d.key, down: 0, up: 0 })),
      ...more.map((m) => ({ key: m.key, branch: `to ${m.branch}`, row: MORE, behind: true, ...flow(m.down, m.up) })),
    ],
    moving: [...rows, ...more],
  };
}

/** The streams on the way to what the pointer is on; undefined when it's on nothing. */
function litBy(over: Over, devices: readonly MapDevice[], hidden: ReadonlySet<string>): Set<string> | undefined {
  if (over === undefined) return undefined;
  const lit = new Set<string>();
  const add = (d: MapDevice): void => {
    lit.add(`to ${d.branch}`);
    lit.add(d.key);
    if (hidden.has(d.key)) lit.add(`${MORE} ${d.branch}`).add(MORE);
  };
  if (over.kind === 'branch') lit.add(`to ${over.key}`);
  for (const d of devices) {
    if (over.kind === 'more' ? hidden.has(d.key) : over.kind === 'branch' ? d.branch === over.key : d.key === over.key) add(d);
  }
  return lit;
}

export function TrafficMapCard({ d, live, ap }: { d: Dashboard; live: Polled<Live>; ap: boolean }): ReactElement {
  const { ref, room } = useRoom();
  const wired = useWiredRates(!ap && d.wifiIncomplete !== true);
  const typed = useQuery(dashboardQueries.lineSpeed()).data;
  const [over, setOver] = useState<Over>();
  const [all, setAll] = useState(false);
  const [picked, setPicked] = useState<string>();
  const [editing, setEditing] = useState(false);
  // the device whose panel is open; the opener stays once there's been one: it says how a save went
  const [opened, setOpened] = useState<MapDevice>();
  const [opener, setOpener] = useState(false);

  const devices = useMemo(
    () => mapDevices(busyDevices(d.clients, wired.rows, 'all'), { answering: d.answering, lan: d.lan }),
    [d.clients, d.answering, d.lan, wired.rows],
  );
  const order = useOrder(devices, over !== undefined);
  const branches = branchesOf(d, devices);
  // a band that went away while it was picked
  const only = branches.find((b) => b.key === picked);
  const slots = room === undefined ? 0 : slotsFor(room.width, room.height);
  // (a device whose panel is open keeps its row: the focus goes back to it)
  const keep = opened?.key ?? (over?.kind === 'device' ? over.key : undefined);
  const shown = show(order, devices, branches, { only: only?.key, all, slots, keep });
  // what the pointer or the focus was on has gone, and an element that's gone never says it was left
  const gone =
    over?.kind === 'device'
      ? !shown.rows.some((r) => r.key === over.key)
      : over?.kind === 'branch'
        ? !branches.some((b) => b.key === over.key)
        : over?.kind === 'more' && shown.folded.length === 0;
  if (gone) setOver(undefined);

  return (
    <Widget
      // the switch's height, there or not: the map would move as it comes and goes with the number of devices
      className="**:data-[slot=widget-aside]:min-h-6.5"
      description={tx('dashboard', 'card.liveToAndFromEachDevice')}
      aside={
        <>
          <Legend queue={queueNow(d, ap).on} />
          {room !== undefined && (devices.length > slots || all) && (
            <Segmented
              size="xs"
              label={tx('dashboard', 'clientsCard.whichDevices')}
              value={all ? 'all' : 'busiest'}
              options={[
                { value: 'busiest', label: tx('dashboard', 'card.busiest') },
                { value: 'all', label: tx('dashboard', 'card.all', { value: formatNumber(devices.length) }) },
              ]}
              onChange={(v) => {
                setAll(v === 'all');
              }}
            />
          )}
          <WidgetLink to={pageLink('clients')}>{tx('dashboard', 'clients.allDevices')}</WidgetLink>
        </>
      }
    >
      <TrafficMap
        d={d}
        live={live.data}
        ap={ap}
        roomRef={ref}
        room={room}
        slots={slots}
        typed={typed}
        devices={devices}
        shown={shown}
        branches={branches}
        only={only}
        cable={wired.unknown ? 'unknown' : wired.waiting ? 'waiting' : 'idle'}
        onPick={setPicked}
        all={all}
        onAll={setAll}
        over={over}
        onOver={setOver}
        opened={opened?.key}
        onOpen={(device) => {
          setOpened(device);
          setOpener(true);
        }}
        onLineSpeed={() => {
          setEditing(true);
        }}
      />
      {opener && (
        <Suspense fallback={null}>
          <DeviceOpener
            opened={opened?.mac === undefined ? undefined : { mac: opened.mac, name: opened.name }}
            onClose={() => {
              setOpened(undefined);
            }}
          />
        </Suspense>
      )}
      {editing && (
        <LineSpeedSheet
          typed={typed ?? {}}
          smartQueue={lineLimits(undefined, d.cake)}
          onClose={() => {
            setEditing(false);
          }}
        />
      )}
    </Widget>
  );
}

function TrafficMap({
  d,
  live,
  ap,
  roomRef,
  room,
  slots,
  typed,
  devices,
  shown: { rows, folded, pool },
  branches,
  only,
  cable,
  onPick,
  all,
  onAll,
  over,
  onOver,
  opened,
  onOpen,
  onLineSpeed,
}: {
  d: Dashboard;
  live: Live | undefined;
  ap: boolean;
  roomRef: RefCallback<HTMLElement>;
  room: { width: number; height: number | undefined } | undefined;
  slots: number;
  typed: LineSpeed | undefined;
  devices: readonly MapDevice[];
  shown: Shown;
  branches: readonly Branch[];
  /** The one branch whose devices show, while one is picked. */
  only: Branch | undefined;
  cable: Cable;
  onPick: (key: string | undefined) => void;
  /** Every device is listed. */
  all: boolean;
  onAll: (all: boolean) => void;
  over: Over;
  onOver: (over: Over) => void;
  /** The device whose panel is open. */
  opened: string | undefined;
  onOpen: (d: MapDevice) => void;
  onLineSpeed: () => void;
}): ReactElement {
  const dense = all && pool > slots;
  const listed = rows.length + (folded.length > 0 ? 1 : 0);
  const layout = room === undefined ? undefined : mapLayout({ ...room, branches: branches.length, rows: listed, dense });
  const scrolls = layout !== undefined && layout.list.content > layout.list.height;
  const shownKeys = new Set(rows.map((r) => r.key));
  const hidden = devices.filter((x) => !shownKeys.has(x.key));
  const hiddenKeys = new Set(hidden.map((x) => x.key));

  const latest = d.history[d.history.length - 1];
  const way = internetGlance(d, ap);
  const online = way.tone === 'success';
  // an access point has no internet port: what its Wi-Fi moves is what its cable to the main router does
  const line = !online
    ? { down: undefined, up: undefined }
    : ap
      ? { down: latest?.wifiDown, up: latest?.wifiUp }
      : { down: latest?.wanDown, up: latest?.wanUp };
  const limits = ap || !online ? { down: undefined, up: undefined } : lineLimits(typed, d.cake);
  const uses = lineUses(line, limits);
  const hot = mostlyBy(fullerWay(uses), devices);
  const most = (key: 'wanDown' | 'wanUp' | 'wifiDown' | 'wifiUp'): number =>
    d.history.reduce((n, h) => Math.max(n, h[key] ?? 0), 0);
  const busiest = ap ? { down: most('wifiDown'), up: most('wifiUp') } : { down: most('wanDown'), up: most('wanUp') };
  const carries = lineCarries(limits, busiest);
  const queue = queueNow(d, ap);
  const slowed = useSlowed(d.cake, latest?.t);
  const away = useMemo(() => (ap ? undefined : awayFrom(live)), [ap, live]);
  const average = coresAverage(d.cores, d.cpu);

  // ---- the stage: what moves ----
  const host = useRef<HTMLDivElement>(null);
  const stage = useRef<Stage>(undefined);
  const [elements] = useState(() => new Map<string, HTMLElement>());
  useLayoutEffect(() => {
    if (host.current === null) return undefined;
    const s = trafficStage(host.current, elements);
    stage.current = s;
    return () => {
      s.stop();
      stage.current = undefined;
    };
  }, [elements]);
  const { theme, dark } = useTheme();
  useEffect(() => {
    stage.current?.recolour();
  }, [theme, dark]);
  const scroller = useRef<HTMLDivElement>(null);
  const onScrolled = (el: HTMLElement): void => {
    stage.current?.scroll(el.scrollTop);
    el.toggleAttribute('data-scrolled', el.scrollTop > 2);
    el.toggleAttribute('data-end', el.scrollTop + el.clientHeight > el.scrollHeight - 2);
  };
  useLayoutEffect(() => {
    if (layout === undefined) return;
    // a list that stops scrolling, or gets shorter, moves without a scroll event
    if (!scrolls) {
      stage.current?.unscroll();
      scroller.current?.removeAttribute('data-scrolled');
    }
    // (asking an element about its scrolling has the browser lay the whole page out first: only one that can scroll)
    else if (scroller.current !== null) onScrolled(scroller.current);
    const { first, pitch, content, height } = layout.list;
    const at = (i: number): number => first + i * pitch;
    const more = folded.length > 0 ? at(rows.length) : Math.min(content, height) - pitch / 2;
    const { trunks, leaves, moving } = streamsOf(
      layout.kind === 'wide',
      branches,
      rows,
      hidden,
      new Set(folded.map((x) => x.key)),
    );
    // how full a line of no known speed is can't be told: a little, while anything moves
    const level = (way: 'down' | 'up'): number => uses[way]?.share ?? ((line[way] ?? 0) >= IDLE_BPS ? 0.12 : 0);
    const scene: Scene = {
      layout,
      trunks,
      leaves,
      senders: sendersOf(moving, line, carries),
      level: [level('down'), level('up')],
      full: [(uses.down?.share ?? 0) >= LINE_FULL, (uses.up?.share ?? 0) >= LINE_FULL],
      queue: queue.on,
      slowing: (slowed ?? 0) > 0,
      late: online ? (away?.late ?? 0) : 0,
      lost: !online,
      cores: d.cores.map((c) => c ?? 0),
      average: average ?? 0,
      // a picked band stays picked out while nothing's under the pointer
      lit: litBy(over ?? (only === undefined ? undefined : { kind: 'branch', key: only.key }), devices, hiddenKeys),
    };
    stage.current?.show(scene, [
      ...rows.map((r, i) => ({ key: r.key, y: at(i), folded: false })),
      { key: MORE, y: more, folded: folded.length === 0 },
      ...hidden.map((x) => ({ key: x.key, y: more, folded: true })),
    ]);
  });
  const row = (key: string): RefCallback<HTMLElement> => {
    return (el) => {
      if (el === null) return undefined;
      elements.set(key, el);
      return () => {
        elements.delete(key);
      };
    };
  };

  // a panel that closes gives the focus back to its device's row, or to the first one when that has gone
  const was = useRef<string>(undefined);
  useEffect(() => {
    if (was.current !== undefined && opened === undefined) {
      const row = elements.get(was.current);
      const back = row !== undefined && !row.inert ? row : elements.get(rows[0]?.key ?? MORE);
      back?.querySelector<HTMLElement>('button, a')?.focus({ preventScroll: true });
    }
    was.current = opened;
  }, [opened, elements, rows]);

  // opening "N more" from the keyboard takes away the button in focus: it goes to the first device that came out
  const next = useRef<string>(undefined);
  useEffect(() => {
    if (next.current === undefined) return;
    elements.get(next.current)?.querySelector<HTMLElement>('button, a')?.focus({ preventScroll: true });
    // into the middle of the list where it's going: it's still on its way there
    const i = rows.findIndex((r) => r.key === next.current);
    if (scroller.current !== null && layout !== undefined && i !== -1)
      scroller.current.scrollTop = layout.list.first + i * layout.list.pitch - layout.list.height / 2;
    next.current = undefined;
  });

  const hovers = (what: NonNullable<Over>): HoverProps => ({
    onPointerEnter: (e) => {
      if (e.pointerType === 'mouse') onOver(what);
    },
    onPointerLeave: () => {
      onOver(undefined);
    },
    onFocus: (e) => {
      // the keyboard's; a tap leaves the focus behind too, with nothing pointing any more
      if (e.currentTarget.matches(':focus-visible')) onOver(what);
    },
    onBlur: () => {
      onOver(undefined);
    },
  });
  // "N more" keeps its last words while it fades out: never "0 more"
  const summed = { count: folded.length, down: 0, up: 0 };
  for (const x of folded) {
    summed.down += x.down ?? 0;
    summed.up += x.up ?? 0;
  }
  const [lastMore, setLastMore] = useState(summed);
  if (folded.length > 0 && (lastMore.count !== summed.count || lastMore.down !== summed.down || lastMore.up !== summed.up))
    setLastMore(summed);
  const more = folded.length > 0 ? summed : lastMore;

  return (
    // as tall as its cell on Home's grid, which --map-given says; on a phone, as tall as what's on it
    <div
      ref={roomRef}
      style={room?.height === undefined && layout !== undefined ? { height: layout.height } : undefined}
      className="relative min-h-0 [--map-given:0] @2xl/home:flex-1 @2xl/home:[--map-given:1]"
      onPointerMove={(e) => {
        const box = e.currentTarget.getBoundingClientRect();
        stage.current?.lookAt(((e.clientX - box.left) / box.width) * 2 - 1, ((e.clientY - box.top) / box.height) * 2 - 1);
      }}
      onPointerLeave={() => {
        stage.current?.lookAt(0, 0);
      }}
    >
      <div ref={host} aria-hidden="true" className="absolute inset-0" />
      {layout !== undefined && (
        <>
          <InternetPlace layout={layout} way={way} away={away} unmeasured={live?.status.enabled === false} />
          <LineLabels layout={layout} line={line} uses={uses} busiest={busiest} onLineSpeed={onLineSpeed} />
          <CoreWords layout={layout} cores={d.cores} />
          <RouterWords
            layout={layout}
            d={d}
            ap={ap}
            online={online}
            devices={devices.length}
            words={lineWords(uses, queue, hot === undefined ? undefined : deviceLabel(hot.name))}
            uses={uses}
            queue={queue}
            away={away}
            average={average}
            slowed={slowed}
            onLineSpeed={onLineSpeed}
          />

          {layout.kind === 'wide' &&
            branches.map((b, i) => {
              const box = layout.branches[i];
              return (
                box !== undefined && (
                  <BranchPlace
                    key={b.key}
                    b={b}
                    box={box}
                    on={only?.key === b.key}
                    says={!b.wifi && !devices.some((x) => x.branch === b.key) ? CABLE_SAYS[cable] : undefined}
                    onPick={onPick}
                    hover={hovers({ kind: 'branch', key: b.key })}
                  />
                )
              );
            })}

          {/* a little wider than its rows, for the scrollbar; what's cut off at either end fades out */}
          <div
            ref={scroller}
            className={cn(
              'absolute',
              scrolls &&
                '[scrollbar-width:thin] overflow-x-clip overflow-y-auto not-data-end:mask-b-from-[calc(100%-1.75rem)] data-scrolled:mask-t-from-[calc(100%-1.75rem)]',
            )}
            style={{
              left: layout.list.x,
              top: layout.list.top,
              width: layout.list.w + (scrolls ? SCROLLBAR : 0),
              height: layout.list.height,
            }}
            onScroll={(e) => {
              onScrolled(e.currentTarget);
            }}
          >
            {pool === 0 ? (
              <p className="absolute inset-0 flex items-center text-sm text-muted-foreground">{nobody(only, branches, cable)}</p>
            ) : null}
            <ul
              aria-label={tx('dashboard', 'glance.devices')}
              className="relative"
              style={{ width: layout.list.w, height: layout.list.content }}
            >
              {[...rows, ...hidden].map((x) => (
                <DeviceRow
                  key={x.key}
                  ref={row(x.key)}
                  d={x}
                  on={layout.kind === 'narrow' ? branches.find((b) => b.key === x.branch)?.label : undefined}
                  height={layout.list.row}
                  carries={carries}
                  dense={layout.list.dense}
                  pair={layout.list.dense || layout.kind === 'narrow' || layout.list.w < PAIR_W}
                  hidden={hiddenKeys.has(x.key)}
                  hover={hovers({ kind: 'device', key: x.key })}
                  open={opened === x.key}
                  onOpen={() => {
                    onOpen(x);
                  }}
                />
              ))}
              <li
                ref={row(MORE)}
                inert={folded.length === 0}
                className="absolute inset-x-0 top-0 will-change-transform"
                style={{ height: layout.list.row }}
              >
                <button
                  type="button"
                  aria-expanded={false}
                  onClick={(e) => {
                    // (a click the keyboard made counts no presses)
                    if (e.detail === 0) next.current = folded[0]?.key;
                    onAll(true);
                  }}
                  {...hovers({ kind: 'more' })}
                  className={cn(PILL, 'cursor-pointer gap-3 pr-4', layout.list.dense ? 'pl-0.5' : 'pl-1')}
                >
                  <span className={cn('grid shrink-0 place-items-center', layout.list.dense ? 'size-6.5' : 'size-9.5')}>
                    <ChevronDownIcon aria-hidden="true" className="size-4 text-muted-foreground" />
                  </span>
                  <span className="flex min-w-0 flex-1 flex-col">
                    <span className="truncate text-sm font-medium">
                      <T ns="dashboard" k="card.more" values={{ value: formatNumber(more.count) }} />
                    </span>
                    <span className="flex gap-x-2 truncate text-xs text-muted-foreground tabular">
                      <Rates down={more.down} up={more.up} pair={layout.kind === 'narrow' || layout.list.w < PAIR_W} />
                    </span>
                  </span>
                </button>
              </li>
            </ul>
          </div>
        </>
      )}
    </div>
  );
}

interface HoverProps {
  onFocus: (e: FocusEvent<HTMLElement>) => void;
  onBlur: () => void;
  onPointerEnter: (e: PointerEvent) => void;
  onPointerLeave: () => void;
}

/** A band's place (or the cables'): its devices' streams run through it, and pressing it shows only them. */
function BranchPlace({
  b,
  box,
  on,
  says,
  onPick,
  hover,
}: {
  b: Branch;
  box: MapLayout['branches'][number];
  on: boolean;
  /** Instead of its traffic, when none of its devices has any that's known. */
  says: string | undefined;
  onPick: (key: string | undefined) => void;
  hover: HoverProps;
}): ReactElement {
  const Icon = b.wifi ? WifiIcon : EthernetPortIcon;
  const { r } = box.node;
  const state = b.broken || b.count === 0 ? undefined : says;
  const rates = <Rates down={b.down} up={b.up} />;
  return (
    <Tooltip>
      <TooltipTrigger
        type="button"
        aria-pressed={on}
        style={{ left: box.x, top: box.y - box.h / 2, width: box.w, height: box.h }}
        onClick={() => {
          onPick(on ? undefined : b.key);
        }}
        {...hover}
        className="group absolute flex cursor-pointer flex-col items-center rounded-lg pt-0.5 text-center focus-visible:outline-none"
      >
        <span
          className={cn(
            STONE,
            'ring-offset-2 ring-offset-card group-focus-visible:ring-2 group-focus-visible:ring-ring',
            on && 'ring-2 ring-primary',
          )}
          style={{ width: 2 * r, height: 2 * r }}
        >
          <Icon aria-hidden="true" className="size-5.5" />
        </span>
        <span className="mt-0.5 max-w-full truncate text-sm/5 font-medium underline-offset-4 group-hover:underline">
          {b.label}
        </span>
        {b.count > 0 && (
          <span className="text-xs/4 text-muted-foreground tabular">{tx('dashboard', 'guest.devices', { count: b.count })}</span>
        )}
        {b.broken ? (
          <span className="flex items-center gap-1.5 text-xs/4 text-muted-foreground">
            <Dot tone="destructive" /> {tx('dashboard', 'state.down')}
          </span>
        ) : b.count === 0 ? (
          <span className="text-xs/4 text-muted-foreground">{tx('dashboard', 'vpnState.noDevices')}</span>
        ) : state !== undefined ? (
          <span className="text-xs/4 whitespace-nowrap text-muted-foreground">{state}</span>
        ) : (
          <span className="sr-only">{rates}</span>
        )}
      </TooltipTrigger>
      <TooltipContent side="top" className="text-pretty">
        <p className="flex gap-x-3 font-medium tabular">
          {state ?? (b.count === 0 ? tx('dashboard', 'card.noDevicesOn', { label: b.label }) : rates)}
        </p>
        <p className="mt-0.5 opacity-80">
          {on
            ? tx('dashboard', 'card.pressToShowEveryDevice')
            : tx('dashboard', 'card.pressToShowOnlyTheDevicesOn', { label: b.label })}
          {b.wifi ? '' : tx('dashboard', 'card.theyUpdateEvery10SecondsOrSo')}
        </p>
      </TooltipContent>
    </Tooltip>
  );
}

/** Round a device's icon, as the cores are round the stone: its part of the line, down over the top and up under it. */
function ShareRing({ down, up }: { down: number; up: number }): ReactElement {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 50 50"
      fill="none"
      strokeWidth="3.2"
      strokeLinecap="round"
      className="absolute inset-[-12%] size-[124%] overflow-visible [&_path]:transition-[stroke-dasharray] [&_path]:duration-slow [&_path]:motion-reduce:transition-none"
    >
      {down > 0 && (
        <path
          d="M2.5 22.5A22.5 22.5 0 0 1 47.5 22.5"
          pathLength={100}
          strokeDasharray={`${String(down)} 200`}
          className="stroke-chart-2"
        />
      )}
      {up > 0 && (
        <path
          d="M2.5 27.5A22.5 22.5 0 0 0 47.5 27.5"
          pathLength={100}
          strokeDasharray={`${String(up)} 200`}
          className="stroke-chart-1"
        />
      )}
    </svg>
  );
}

/** Opens a device's panel; one whose MAC isn't known has none, and leads to All devices. */
function DeviceButton({
  d,
  onOpen,
  hover,
  className,
  children,
}: {
  d: MapDevice;
  onOpen: () => void;
  hover: HoverProps;
  className: string;
  children: ReactNode;
}): ReactElement {
  return d.mac === undefined ? (
    <Link {...pageLink('clients')} {...hover} className={className}>
      {children}
    </Link>
  ) : (
    <button type="button" aria-haspopup="dialog" onClick={onOpen} {...hover} className={cn(className, 'cursor-pointer')}>
      {children}
    </button>
  );
}

/** A device's row: its name and what it's moving; pressing it opens its panel. */
function DeviceRow({
  ref,
  d,
  on,
  height,
  carries,
  dense,
  pair,
  hidden,
  hover,
  open,
  onOpen,
}: {
  ref: RefCallback<HTMLElement>;
  d: MapDevice;
  /** What it's on, where the map has no place that says so. */
  on: string | undefined;
  height: number;
  /** What the line carries each way, bit/s: its ring is its part of that. */
  carries: { down: number; up: number };
  dense: boolean;
  /** Its two speeds say their unit once. */
  pair: boolean;
  /** Behind "N more", or not on the branch that's picked. */
  hidden: boolean;
  hover: HoverProps;
  /** Its panel is open, or on its way. */
  open: boolean;
  onOpen: () => void;
}): ReactElement {
  const kind = deviceKind(d.name);
  const Icon = kind === undefined ? MonitorSmartphoneIcon : KIND_ICON[kind];
  const quiet = (d.down ?? 0) < IDLE_BPS && (d.up ?? 0) < IDLE_BPS;
  const part = (bps: number | undefined, of: number): number => ringPart((bps ?? 0) < IDLE_BPS ? 0 : (bps ?? 0) / of);
  return (
    <li
      ref={ref}
      inert={hidden}
      className="absolute inset-x-0 top-0 transition-[height] duration-slow ease-standard will-change-transform motion-reduce:transition-none"
      style={{ height }}
    >
      <DeviceButton
        d={d}
        onOpen={onOpen}
        hover={hover}
        className={cn(
          PILL,
          dense ? 'gap-2.5 pr-3.5 pl-0.5' : on === undefined ? 'gap-3 pr-4 pl-1' : 'gap-2.5 pr-2.5 pl-1',
          open && 'bg-accent',
        )}
      >
        <span className={cn(STONE, 'relative', dense ? 'size-6.5' : 'size-9')}>
          <Icon aria-hidden="true" className={dense ? 'size-3.5' : 'size-4.5'} />
          <ShareRing down={part(d.down, carries.down)} up={part(d.up, carries.up)} />
        </span>
        <span className={cn('flex min-w-0 flex-1', dense ? 'items-baseline justify-between gap-3' : 'flex-col')}>
          <span className="flex min-w-0 items-baseline justify-between gap-2">
            <span
              className={cn(
                'truncate text-sm',
                d.name === undefined || (dense && quiet) ? 'text-muted-foreground' : 'font-medium',
              )}
            >
              {deviceLabel(d.name)}
            </span>
            {on !== undefined && !dense && <span className="shrink-0 text-xs text-muted-foreground">{on}</span>}
          </span>
          <span className={cn('flex min-w-0 gap-x-2 text-xs text-muted-foreground tabular', dense && 'shrink-0')}>
            <Rates down={d.down} up={d.up} pair={pair} />
          </span>
        </span>
      </DeviceButton>
    </li>
  );
}
