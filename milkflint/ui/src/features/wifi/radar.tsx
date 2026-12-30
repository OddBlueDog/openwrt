import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
import { T } from '@/i18n/react';
// Radar detection (DFS) on the 5 GHz band. Some 5 GHz channels are shared
// with weather and military radar: before using one the router listens for
// radar (a minute, longer on weather radar channels), and when it hears any
// it leaves those channels for 30 minutes. What it has heard and done, from
// hostapd's radar events (the router's radar-log service keeps them on its
// storage), and the radar channels' state now.
import { Link } from '@tanstack/react-router';
import { pageLink } from '@/lib/router';
import { CheckCircle2Icon, LoaderCircleIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useEffect, useState } from 'react';
import { Button } from '@/components/ui/button';
import { CardHeading } from '@/components/card-heading';
import { Card, CardContent } from '@/components/ui/card';
import { useLive } from '@/lib/query/use-live';
import type { Radar, RadarEvent } from '@/lib/api/wireless';
import { wifiQueries } from './queries';
import { cn } from '@/lib/utils';
import { blockAround, describeChannels } from './channels';
import { Note } from '@/components/note';

/** How long a channel stays off limits after radar (the kernel's non-occupancy period). */
const NOP_S = 1800;
/** hostapd's events from the driver give the width as enum chan_width: 20 (no HT), 20, 40, 80, 80+80, 160. */
const DRIVER_WIDTHS = [20, 20, 40, 80, 80, 160];
const SHOWN = 8;

const channelOf = (mhz: number): number => (mhz - 5000) / 5;

/** The channels an event is about, and their width. */
function blockOfEvent(ev: RadarEvent): { block: number[]; width: number } | undefined {
  const f = ev.fields;
  // hostapd's own radar check: width 0 (20 or 40 MHz, by sec_chan), 1 (80), 2 (160), 3 (80+80); seg0 the centre channel
  if (f.sec_chan !== undefined && f.width !== undefined && f.seg0 !== undefined) {
    const chan = Number(f.chan);
    const sec = Number(f.sec_chan);
    if (f.width === '0')
      return sec === 0 ? { block: [chan], width: 20 } : { block: [chan, chan + 4 * sec].sort((a, b) => a - b), width: 40 };
    const width = f.width === '2' ? 160 : 80;
    return { block: blockAround(Number(f.seg0), width), width };
  }
  // from the driver: the width as enum chan_width, the centre in MHz (cf1, or seg0 for a check the driver runs)
  const centre = f.cf1 ?? f.seg0;
  const code = f.chan_width ?? f.width;
  if (centre !== undefined && code !== undefined && Number(centre) > 0) {
    const width = DRIVER_WIDTHS[Number(code)] ?? 20;
    return { block: blockAround(channelOf(Number(centre)), width), width };
  }
  if (f.chan !== undefined) return { block: [Number(f.chan)], width: 20 };
  if (f.freq !== undefined) return { block: [channelOf(Number(f.freq))], width: 20 };
  return undefined;
}

function where(ev: RadarEvent): string {
  const b = blockOfEvent(ev);
  if (b === undefined) return tx('wifi', 'radar.where.unknown');
  return `${describeChannels(b.block)}${b.width > 20 ? tx('wifi', 'radar.mHz', { width: String(b.width) }) : ''}`;
}

/**
 * The channels radar put off limits: the radar channels of the block the
 * network was on (hostapd gives the control channel's frequency, the radar
 * counts for the whole block).
 */
function offLimits(ev: RadarEvent, dfs: ReadonlySet<number>): string {
  const hit = (blockOfEvent(ev)?.block ?? []).filter((c) => dfs.has(c));
  return hit.length > 0 ? describeChannels(hit) : tx('wifi', 'radar.offLimits.unknown');
}

interface Row {
  ms: number;
  kind: 'radar' | 'ok' | 'stopped' | 'info';
  text: string;
}

/**
 * The log as rows, newest first: a check that ended without a result
 * (hostapd left its radar-check state other than for ENABLED, right after
 * starting one) gets a row of its own; channels usable again within a few
 * seconds of each other are one row.
 */
function rowsOf(events: readonly RadarEvent[], dfs: ReadonlySet<number>): Row[] {
  const rows: Row[] = [];
  const last = new Map<string, string>();
  let nop: { row: Row; channels: number[]; ms: number } | undefined;
  for (const ev of events) {
    const f = ev.fields;
    const prev = last.get(ev.iface);
    if (ev.event !== 'NOP-FINISHED') nop = undefined;
    switch (ev.event) {
      case 'CAC-START':
        rows.push({
          ms: ev.ms,
          kind: 'info',
          text: tx('wifi', 'radar.radarCheckStartedOn', {
            value: where(ev),
            value2: f.cac_time === undefined ? '' : `, ${f.cac_time.replace(/s$/, ' s')}`,
          }),
        });
        break;
      case 'CAC-COMPLETED':
        if (f.success === '1')
          rows.push({ ms: ev.ms, kind: 'ok', text: tx('wifi', 'radar.noRadarHeardInUse', { value: where(ev) }) });
        else if (f.radar_detected === '1')
          rows.push({ ms: ev.ms, kind: 'radar', text: tx('wifi', 'radar.radarHeardDuringTheCheckOf', { value: where(ev) }) });
        else
          rows.push({ ms: ev.ms, kind: 'stopped', text: tx('wifi', 'radar.theRadarCheckOfDidntFinish', { value: where(ev) }) });
        break;
      case 'LEFT':
        if (f.state !== 'ENABLED' && prev === 'CAC-START')
          rows.push({
            ms: ev.ms,
            kind: 'stopped',
            text: tx('wifi', 'radar.log.cacStopped'),
          });
        break;
      case 'RADAR-DETECTED':
        rows.push({
          ms: ev.ms,
          kind: 'radar',
          text:
            f.scan === '1'
              ? tx('wifi', 'radar.radarHeardDuringARadarScanOf', {
                  value: where(ev),
                  value2: f.after ?? '?',
                  value3: offLimits(ev, dfs),
                })
              : tx('wifi', 'radar.radarHeardWhileOnOffLimitsFor', { value: where(ev), value2: offLimits(ev, dfs) }),
        });
        break;
      case 'SCAN-START':
        rows.push({
          ms: ev.ms,
          kind: 'info',
          text: tx('wifi', 'radar.radarScanOfStartedS5GHz', { value: where(ev), value2: f.seconds ?? '?' }),
        });
        break;
      case 'SCAN-END':
        if (f.reason === 'watchdog') rows.push({ ms: ev.ms, kind: 'stopped', text: tx('wifi', 'radar.log.scanWatchdog') });
        else if (f.result === 'clear')
          rows.push({
            ms: ev.ms,
            kind: 'ok',
            text: tx('wifi', 'radar.radarScanOfNoRadarHeardIn', { value: where(ev), value2: f.listened ?? '?' }),
          });
        else if (f.result === 'stopped')
          rows.push({
            ms: ev.ms,
            kind: 'stopped',
            text: tx('wifi', 'radar.radarScanOfStoppedAfterS', { value: where(ev), value2: f.listened ?? '?' }),
          });
        break;
      case 'NEW-CHANNEL':
        rows.push({ ms: ev.ms, kind: 'info', text: tx('wifi', 'radar.movedTheNetworkToChannel', { value: f.chan ?? '?' }) });
        break;
      case 'NOP-FINISHED': {
        const chans = blockOfEvent(ev)?.block ?? [];
        if (nop !== undefined && ev.ms - nop.ms < 5000) {
          nop.channels.push(...chans);
          nop.ms = ev.ms;
          nop.row.text = tx('wifi', 'radar.usableAgain30MinutesAfterRadar', { value: describeChannels(nop.channels) });
        } else {
          const row: Row = {
            ms: ev.ms,
            kind: 'ok',
            text: tx('wifi', 'radar.usableAgain30MinutesAfterRadar', { value: describeChannels(chans) }),
          };
          rows.push(row);
          nop = { row, channels: [...chans], ms: ev.ms };
        }
        break;
      }
      case 'PRE-CAC-EXPIRED':
        rows.push({ ms: ev.ms, kind: 'info', text: tx('wifi', 'radar.theEarlierRadarCheckOfExpired', { value: where(ev) }) });
        break;
      default:
        rows.push({ ms: ev.ms, kind: 'info', text: ev.event });
    }
    if (ev.event !== 'LEFT') last.set(ev.iface, ev.event);
  }
  return rows.reverse();
}

function time(ms: number): string {
  return new Date(ms).toLocaleString(undefined, {
    day: 'numeric',
    month: 'short',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  });
}

function capitalize(s: string): string {
  return s.charAt(0).toUpperCase() + s.slice(1);
}

/** What's happening now: radar heard (channels off limits), a check running, or the last radar heard. */
function Status({ radar }: { radar: Radar }): ReactElement {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = window.setInterval(() => {
      setNow(Date.now());
    }, 1000);
    return () => {
      window.clearInterval(t);
    };
  }, []);
  const blocked = radar.channels.filter((c) => c.state === 'unavailable');
  const left = Math.max(0, ...blocked.map((c) => NOP_S - (c.for_s ?? 0)));
  // a check still running: the last event is its start, and its time isn't up
  const latest = radar.events.at(-1);
  const cac = latest?.event === 'CAC-START' ? latest : undefined;
  const cacS = Number(cac?.fields.cac_time?.replace(/s$/, '') ?? 60);
  const checking = cac !== undefined && now < cac.ms + (cacS + 5) * 1000 ? cac : undefined;
  const heard = radar.events.findLast((e) => e.event === 'RADAR-DETECTED');
  const first = radar.events[0];
  return (
    <div className="flex flex-col gap-3">
      {blocked.length > 0 && (
        <Note
          tone="warning"
          icon={<TriangleAlertIcon />}
          title={tx('wifi', 'radar.radarHeard', { value: heard === undefined ? '' : ` ${time(heard.ms)}` })}
        >
          <T
            ns="wifi"
            k="radar.blockedUntil"
            values={{
              channels: describeChannels(
                blocked.map((c) => c.channel),
                true,
              ),
              minutes: Math.max(1, Math.ceil(left / 60)),
            }}
          />
        </Note>
      )}
      {checking !== undefined && (
        <Note
          tone="info"
          icon={<LoaderCircleIcon className="motion-safe:animate-spin" />}
          title={tx('wifi', 'radar.status.listening')}
        >
          <T
            ns="wifi"
            k="radar.checkingAboutSLeftThe5GHz"
            values={{ value: where(checking), value2: String(Math.max(1, Math.ceil((checking.ms + cacS * 1000 - now) / 1000))) }}
          />
        </Note>
      )}
      {blocked.length === 0 && checking === undefined && (
        <Note
          tone="success"
          icon={<CheckCircle2Icon />}
          title={
            heard === undefined ? tx('wifi', 'radar.status.none') : tx('wifi', 'radar.lastRadarHeard', { value: time(heard.ms) })
          }
        >
          {heard === undefined
            ? first === undefined
              ? radar.logging === false
                ? tx('wifi', 'radar.status.logOff')
                : tx('wifi', 'radar.status.logEmpty')
              : tx('wifi', 'radar.sinceWhenTheLogStarts', { value: time(first.ms) })
            : tx('wifi', 'radar.whileOnItsRadarChannelsWereOff', { value: where(heard) })}
        </Note>
      )}
    </div>
  );
}

/** The radar channels by state now. */
function Channels({ radar }: { radar: Radar }): ReactElement | null {
  const groups = [
    { state: 'available', label: tx('wifi', 'radar.channels.available') },
    { state: 'usable', label: tx('wifi', 'radar.channels.usable') },
    { state: 'unavailable', label: tx('wifi', 'radar.channels.unavailable') },
  ]
    .map((g) => ({ ...g, channels: radar.channels.filter((c) => c.state === g.state).map((c) => c.channel) }))
    .filter((g) => g.channels.length > 0);
  if (groups.length === 0) return null;
  return (
    <dl className="grid gap-x-4 gap-y-1 text-sm sm:grid-cols-[auto_1fr]">
      {groups.map((g) => (
        <div key={g.state} className="contents">
          <dt className="text-muted-foreground">{g.label}</dt>
          <dd>{capitalize(describeChannels(g.channels))}</dd>
        </div>
      ))}
    </dl>
  );
}

const dot: Record<Row['kind'], string> = {
  radar: 'bg-warning',
  ok: 'bg-success',
  stopped: 'bg-muted-foreground',
  info: 'bg-info',
};

function Log({ radar }: { radar: Radar }): ReactElement {
  const [all, setAll] = useState(false);
  const rows = rowsOf(radar.events, new Set(radar.channels.map((c) => c.channel)));
  const off =
    radar.logging === false ? (
      <p className="text-sm text-muted-foreground">
        {tx('wifi', 'radar.theRadarLogIsOffSoNew')}{' '}
        <Link {...pageLink('logs', 'radar')} className="font-medium text-foreground underline underline-offset-2">
          {tx('wifi', 'radar.logs')}
        </Link>
        {carryOn(tx('wifi', 'radar.page'))}
      </p>
    ) : undefined;
  if (rows.length === 0) return off ?? <p className="text-sm text-muted-foreground">{tx('wifi', 'radar.log.empty')}</p>;
  const shown = all ? rows : rows.slice(0, SHOWN);
  return (
    <div className="flex flex-col gap-2">
      {off}
      <ol className="flex flex-col gap-1.5">
        {shown.map((r) => (
          <li key={`${String(r.ms)}-${r.text}`} className="flex items-start gap-2 text-sm">
            <span className={cn('mt-1.5 size-2 shrink-0 rounded-full', dot[r.kind])} aria-hidden />
            <span className="w-32 shrink-0 text-xs leading-5 text-muted-foreground tabular sm:w-36">{time(r.ms)}</span>
            <span className="min-w-0">{r.text}</span>
          </li>
        ))}
      </ol>
      {rows.length > SHOWN && (
        <Button
          variant="link"
          size="sm"
          className="self-start px-0"
          onClick={() => {
            setAll((a) => !a);
          }}
        >
          {all ? tx('wifi', 'showFewer') : tx('wifi', 'airtimeCard.showAll', { length: String(rows.length) })}
        </Button>
      )}
    </div>
  );
}

export function RadarCard({ id, className }: { id?: string; className?: string }): ReactElement | null {
  const bands = useLive(wifiQueries.radar()).data;
  if (bands === undefined || bands.length === 0) return null;

  return (
    <Card id={id} className={cn('scroll-mt-20', className)}>
      <CardHeading title={tx('wifi', 'state.radarLink')} description={tx('wifi', 'radar.description')} />
      <CardContent className="flex flex-col gap-4">
        {bands.map((b) =>
          b.radar === undefined ? (
            <p key={b.radio} className="text-sm text-muted-foreground">
              {tx('wifi', 'unknownFirmware')}
            </p>
          ) : (
            <div key={b.radio} className="flex flex-col gap-4">
              <Status radar={b.radar} />
              <Channels radar={b.radar} />
              <Log radar={b.radar} />
            </div>
          ),
        )}
      </CardContent>
    </Card>
  );
}
