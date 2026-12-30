import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import type { ReactElement, ReactNode } from 'react';
import { type Column, DataTable } from '@/components/data-table';
import { formatNumber } from '@/lib/format';
import { cn } from '@/lib/utils';
import { percentile } from './analysis';
import type { RunMember, RunSettings } from './api';
import { LinkLine } from './member-card';
import { clockText } from './phases';
import { type RunData, reportRun } from './run-data';
import { memberTiming, phasesReached } from './timing';
import { agentText, parseAgent } from './ua';

const signedMs = (v: number | undefined): string =>
  v === undefined ? '—' : `${v >= 0 ? '+' : '−'}${formatNumber(Math.abs(v), Math.abs(v) < 10 ? 1 : 0)} ms`;

interface TimingRow {
  m: RunMember;
  notes: string[];
  phases: ReactNode;
  typical: string;
  worst: string;
  clock: string;
}

const who = (r: TimingRow): ReactElement => (
  <>
    <div className="font-medium">{r.m.name}</div>
    <div className="text-xs text-muted-foreground">{agentText(parseAgent(r.m.ua))}</div>
    {r.notes.length > 0 && <div className="text-xs text-warning">{r.notes.join(' · ')}</div>}
  </>
);

const figure = 'text-right whitespace-nowrap tabular';
// in the run's order: few devices, nothing to sort
const timingColumns: readonly Column<TimingRow>[] = [
  {
    get label(): string {
      return tx('test-bench', 'member.column.device');
    },
    cell: who,
  },
  {
    get label(): string {
      return tx('test-bench', 'member.column.connected');
    },
    cell: (r) => <LinkLine link={r.m.link} />,
    className: 'text-xs',
  },
  {
    get label(): string {
      return tx('test-bench', 'info.timing.phases');
    },
    cell: (r) => r.phases,
    className: figure,
  },
  {
    get label(): string {
      return tx('test-bench', 'info.timing.typical');
    },
    cell: (r) => r.typical,
    className: figure,
  },
  {
    get label(): string {
      return tx('test-bench', 'info.timing.worst');
    },
    cell: (r) => r.worst,
    className: figure,
  },
  {
    get label(): string {
      return tx('test-bench', 'member.column.clock');
    },
    cell: (r) => r.clock,
    className: figure,
  },
];

/** A device's card when narrow: who, how connected, then its figures two by two. */
const timingCard = (r: TimingRow): ReactElement => (
  <div className="flex flex-col gap-2 px-4 py-3 text-sm">
    <div>{who(r)}</div>
    <div className="text-xs">
      <LinkLine link={r.m.link} />
    </div>
    <dl className="grid grid-cols-2 gap-x-4 gap-y-1.5">
      <Item label={tx('test-bench', 'info.timing.phasesStarted')}>{r.phases}</Item>
      <Item label={tx('test-bench', 'member.column.clock')}>{r.clock}</Item>
      <Item label={tx('test-bench', 'info.timing.typical')}>{r.typical}</Item>
      <Item label={tx('test-bench', 'info.timing.worst')}>{r.worst}</Item>
    </dl>
  </div>
);

/** Each device: how it was connected, the phases it started, how close to time, and how far its clock could be off. A table when there's room, a card each when not. */
export function TimingTable({ data }: { data: RunData }): ReactElement {
  const reached = phasesReached(reportRun(data), data.meta.schedule.phases);
  const rows = data.meta.members.map((m): TimingRow => {
    const recs = data.records.get(m.id) ?? [];
    const t = recs.length === 0 ? undefined : memberTiming(recs, reached);
    const notes = [
      t === undefined ? tx('test-bench', 'info.timing.sentNothing') : undefined,
      t?.hidden === true ? tx('test-bench', 'run.member.hidden') : undefined,
      t?.lost === true ? tx('test-bench', 'info.timing.lost') : undefined,
    ].filter((x) => x !== undefined);
    return {
      m,
      notes,
      phases: (
        <span className={cn(t !== undefined && t.marked < t.phases && 'text-warning')}>
          {t === undefined ? '—' : `${String(t.marked)} / ${String(t.phases)}`}
        </span>
      ),
      typical: signedMs(t?.skewMedian),
      worst: signedMs(t?.skewWorst),
      clock:
        t?.uncertainty === undefined
          ? '—'
          : tx('test-bench', 'member.clock.uncertainty', { value: formatNumber(t.uncertainty, 1) }),
    };
  });
  return (
    <DataTable
      label={tx('test-bench', 'runInfo.eachDevicesTiming')}
      columns={timingColumns}
      rows={rows}
      rowKey={(r) => r.m.id}
      empty={tx('test-bench', 'empty.NoDevicesTookPart')}
      framed={false}
      card={timingCard}
    />
  );
}

function Item({ label, children }: { label: string; children: ReactNode }): ReactElement {
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="text-sm break-words tabular">{children}</dd>
    </div>
  );
}

const pct = (share: number): string => `${formatNumber(share * 100, share < 0.1 ? 1 : 0)}%`;
const onOff = (v: string | null | undefined): string => (v === '1' ? tx('common', 'on') : tx('common', 'off'));

function sqmText(s: RunSettings): string {
  const q = s.sqm.find((x) => x.enabled === '1');
  if (q === undefined) return tx('test-bench', 'info.off');
  const rate = (kbit: number | null | undefined): string =>
    kbit === null || kbit === undefined || kbit <= 0
      ? tx('test-bench', 'info.sqm.notShaped')
      : `${formatNumber(kbit / 1000, kbit < 10000 ? 1 : 0)} Mbit/s`;
  const how = [q.qdisc, q.script, q.use_mq === '1' ? tx('test-bench', 'info.sqm.mq') : undefined]
    .filter((x) => x !== undefined && x !== null && x !== '')
    .join(', ');
  return tx('test-bench', 'runInfo.downloadUpload', {
    value: rate(q.download),
    value2: rate(q.upload),
    value3: how === '' ? '' : ` (${how})`,
  });
}

const bands: Record<string, string> = { '2g': '2.4 GHz', '5g': '5 GHz', '6g': '6 GHz', '60g': '60 GHz' };

function wifiText(s: RunSettings): string {
  if (s.wifi.length === 0) return tx('test-bench', 'info.wifi.none');
  return s.wifi
    .map((r) => {
      const parts = [
        r.band === undefined || r.band === null ? r.radio : (bands[r.band] ?? r.band),
        r.channel === undefined || r.channel === null ? undefined : tx('test-bench', 'info.channel', { channel: r.channel }),
        r.htmode,
      ];
      return `${parts.filter((x) => x !== undefined && x !== null && x !== '').join(' ')}${r.disabled === '1' ? tx('test-bench', 'runInfo.radioOff') : ''}`;
    })
    .join(' · ');
}

/** What the run was: its plan, when and by whom, the devices, the router and its settings, and what the bench cost it. */
export function RunInfo({ data }: { data: RunData }): ReactElement {
  const m = data.meta;
  const s = m.settings;
  const self = data.router.flatMap((l) => (l.self === undefined ? [] : [l.self.reduce((a, b) => a + b, 0)]));
  const cost = data.router.flatMap((l) => (l.cost_ms === undefined ? [] : [l.cost_ms])).sort((a, b) => a - b);
  const scans = data.router.flatMap((l) => (l.ct_scan?.ms === undefined ? [] : [l.ct_scan.ms])).sort((a, b) => a - b);
  const started = new Date(m.created_wall * 1000);
  const ended = data.end;
  return (
    <section className="flex flex-col gap-4">
      <h3 className="text-sm font-semibold">{tx('test-bench', 'info.title')}</h3>
      <dl className="grid grid-cols-1 gap-x-6 gap-y-3 sm:grid-cols-2 lg:grid-cols-3">
        <Item label={tx('test-bench', 'bench.run.title')}>
          {m.schedule.name ?? tx('test-bench', 'bench.run.title')} · {String(m.schedule.phases.length)}{' '}
          {tx('test-bench', 'runInfo.phases')} {clockText(m.schedule.length)}
          {m.schedule.dry ? tx('test-bench', 'runInfo.rehearsal') : ''}
        </Item>
        <Item label={tx('test-bench', 'info.started')}>
          {started.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })}
          {m.coordinator !== null &&
            m.coordinator !== undefined &&
            tx('test-bench', 'runInfo.by', { coordinator: m.coordinator })}
        </Item>
        <Item label={tx('test-bench', 'info.ended.label')}>
          {ended === null
            ? tx('test-bench', 'info.ended.none')
            : ended.reason === 'completed'
              ? tx('test-bench', 'runInfo.onScheduleAfter', { value: clockText(ended.at - m.t0) })
              : tx('test-bench', 'runInfo.earlyAfter', { value: clockText(Math.max(0, ended.at - m.t0)), reason: ended.reason })}
        </Item>
        <Item label={tx('test-bench', 'info.router')}>
          {s.model === null && s.firmware === null
            ? '—'
            : [s.model, s.firmware].filter((x) => x !== undefined && x !== null).join(' · ')}
        </Item>
        <Item label={tx('test-bench', 'info.sqm.label')}>{sqmText(s)}</Item>
        <Item label={tx('test-bench', 'info.offload.label')}>
          {s.firewall.flow_offloading === '1'
            ? tx('test-bench', 'runInfo.onForBridgedTraffic', {
                value: s.firewall.flow_offloading_hw === '1' ? tx('test-bench', 'runInfo.inHardwareToo') : '',
                value2: onOff(s.firewall.flow_offloading_bridge),
              })
            : tx('test-bench', 'info.off')}
        </Item>
        <Item label={tx('menu', 'group.wifi')}>{wifiText(s)}</Item>
        <Item label="DNS">
          {data.dns.upstream === 'dnsproxy'
            ? tx('test-bench', 'info.dns.dnsproxy')
            : data.dns.upstream === 'server'
              ? tx('test-bench', 'info.dns.server')
              : '—'}
          {s.dns !== undefined && s.dns !== null && (
            <span className="block text-xs text-muted-foreground">
              <T ns="test-bench" k="runInfo.dNSPagesMode" values={{ dns: s.dns }} />
            </span>
          )}
        </Item>
        <Item label={tx('test-bench', 'check.overhead.title')}>
          {self.length === 0
            ? '—'
            : tx('test-bench', 'runInfo.ofACoreOnAverageAtMost', {
                value: pct(self.reduce((a, b) => a + b, 0) / self.length),
                value2: pct(Math.max(...self)),
              })}
          {cost.length > 0 && (
            <span className="block text-xs text-muted-foreground">
              {tx('test-bench', 'runInfo.aSampleTook')} {formatNumber(percentile(cost, 0.5) ?? 0, 1)}{' '}
              {tx('test-bench', 'runInfo.msTypically')}
              {scans.length > 0 &&
                tx('test-bench', 'runInfo.aConnectionScanMs', { value: formatNumber(percentile(scans, 0.5) ?? 0, 1) })}
            </span>
          )}
        </Item>
      </dl>
      <TimingTable data={data} />
    </section>
  );
}
