import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { type ReactElement, useMemo } from 'react';
import { type Column, DataTable } from '@/components/data-table';
import { formatNumber } from '@/lib/format';
import type { ReportRun } from './analysis';
import type { RunMember, Schedule } from './api';
import {
  type DeviceSite,
  deviceSites,
  deviceSummary,
  dnsmasqAdds,
  type RouterDns,
  type RouterSite,
  routerSites,
  siteMedian,
  type Timed,
  viaNames,
  wildcardSites,
} from './dns-pages';
import type { RunData } from './run-data';
import { distinctNames } from './summary';

const ms = (v: number | undefined): string => (v === undefined ? '—' : formatNumber(v, v < 1 ? 2 : v < 10 ? 1 : 0));

function TimedCell({ t, extra }: { t: Timed; extra?: ReactElement | false | undefined }): ReactElement {
  if (t.n === 0) return <span className="text-muted-foreground">—</span>;
  return (
    <span className="inline-flex flex-col items-end">
      <span>
        {ms(t.median)} <span className="text-muted-foreground">ms</span>
      </span>
      {t.failed > 0 && (
        <span className="text-xs text-warning">
          <T ns="test-bench" k="dnsReport.ofUnanswered" values={{ failed: String(t.failed), n: String(t.n) }} />
        </span>
      )}
      {extra}
    </span>
  );
}

const upstreamName = {
  get dnsproxy(): string {
    return tx('test-bench', 'dns.upstream.dnsproxy');
  },
  get server(): string {
    return tx('test-bench', 'dns.upstream.server');
  },
} as const;

/** A device's page load, first and again, and its lookup, for one site or the typical one. */
function LoadCell({
  first,
  repeat,
  lookup,
  failed,
  failedWord,
}: {
  first: number | undefined;
  repeat: number | undefined;
  lookup: string;
  failed: number;
  failedWord: string;
}): ReactElement {
  return (
    <span className="inline-flex flex-col items-end">
      <span>
        {ms(first)} <span className="text-muted-foreground">· {ms(repeat)} ms</span>
      </span>
      <span className="text-xs text-muted-foreground">{lookup}</span>
      {failed > 0 && (
        <span className="text-xs text-warning">
          {String(failed)} {failedWord}
        </span>
      )}
    </span>
  );
}

const figure = 'text-right whitespace-nowrap tabular';

const siteNotes = (s: RouterSite): ReactElement => (
  <>
    {s.wildcard && (
      <span className="block text-xs font-normal text-muted-foreground">{tx('test-bench', 'dns.site.wildcard')}</span>
    )}
    {s.errors > 0 && (
      <span className="block text-xs font-normal text-destructive">
        <T ns="test-bench" k="dnsReport.lookupsFailedWithAnError" values={{ errors: String(s.errors) }} />
      </span>
    )}
  </>
);
const timedColumn = (label: string, t: (s: RouterSite) => Timed): Column<RouterSite> => ({
  label,
  cell: (s) => <TimedCell t={t(s)} />,
  className: figure,
});

/** The router's lookups, a site a row in the order first looked up; the upstream alone when dnsmasq passes lookups on. */
function routerColumns(upstream: RouterDns['upstream']): readonly Column<RouterSite>[] {
  return [
    {
      label: tx('test-bench', 'dns.column.site'),
      cell: (s) => (
        <>
          {s.site}
          {siteNotes(s)}
        </>
      ),
      className: 'font-medium',
    },
    timedColumn(tx('test-bench', 'dns.madeUp'), (s) => s.cold),
    ...(upstream === null ? [] : [timedColumn(upstreamName[upstream], (s) => s.up)]),
    timedColumn(tx('test-bench', 'dns.passedOn'), (s) => s.passedOn),
    {
      label: tx('test-bench', 'dns.cached'),
      cell: (s) => (
        <TimedCell
          t={s.fromCache}
          extra={
            s.rounds > 0 && (
              <span className="text-xs text-muted-foreground">
                <T
                  ns="test-bench"
                  k="dnsReport.cachedAlreadyInOfRounds"
                  values={{ cachedFirst: String(s.cachedFirst), rounds: String(s.rounds) }}
                />
              </span>
            )
          }
        />
      ),
      className: figure,
    },
  ];
}

/** A row of the matrix: a site, or (null) the typical site, every site together, which comes first. */
interface LoadRow {
  site: string | null;
}

/** A device's loads for the typical site, or for one. */
function loadCell(sites: ReadonlyMap<string, DeviceSite>, site: string | null, wild: ReadonlySet<string>): ReactElement {
  if (site === null) {
    const sum = deviceSummary(sites, wild);
    return (
      <LoadCell
        first={sum.first}
        repeat={sum.repeat}
        lookup={tx('test-bench', 'dns.lookupTime', { time: ms(sum.lookup) })}
        failed={sum.failed}
        failedWord={tx('test-bench', 'failedWord.LoadsFailed')}
      />
    );
  }
  const d = sites.get(site);
  if (d === undefined) return <span className="text-muted-foreground">—</span>;
  return (
    <LoadCell
      first={d.first}
      repeat={siteMedian(d.repeats)}
      lookup={
        wild.has(site)
          ? tx('test-bench', 'dns.lookupNotTimed')
          : tx('test-bench', 'dnsReport.lookupMs', { value: ms(siteMedian(d.lookups)) })
      }
      failed={d.failed}
      failedWord={tx('test-bench', 'dnsReport.failedWord')}
    />
  );
}

const typicalRow = (r: LoadRow): { className?: string } =>
  r.site === null ? { className: 'bg-muted/40 hover:bg-muted/40' } : {};

/** DNS and page loads over the run: the router's lookups per site, then each device's page loads and lookups. Tables when there's room, a card a row when not. */
export function DnsReport({
  data,
  run,
  schedule,
  members,
}: {
  data: RunData;
  run: ReportRun;
  schedule: Schedule;
  members: readonly RunMember[];
}): ReactElement | null {
  const hasPhases = schedule.phases.some((p) => p.kind === 'dns' || p.kind === 'household');
  const router = useMemo(() => routerSites(data.dns.lookups), [data.dns.lookups]);
  const devices = useMemo(() => {
    const out = new Map<string, Map<string, DeviceSite>>();
    for (const [id, recs] of data.records) {
      const sites = deviceSites(recs);
      if (sites.size > 0) out.set(id, sites);
    }
    return out;
  }, [data.records]);
  const upstream = data.dns.upstream;
  const siteColumns = useMemo(() => routerColumns(upstream), [upstream]);
  // sites down, a column a device (in the order they sent records); nothing sorts in a matrix
  const loadColumns = useMemo((): readonly Column<LoadRow>[] => {
    const wild = wildcardSites(router, devices.values());
    const names = distinctNames(members);
    return [
      {
        label: tx('test-bench', 'dns.column.site'),
        cell: (r) => r.site ?? tx('test-bench', 'dns.typicalSite'),
        className: 'font-medium',
      },
      ...[...devices].map(([id, sites]): Column<LoadRow> => ({
        label: names.get(id) ?? id,
        cell: (r) => loadCell(sites, r.site, wild),
        className: figure,
      })),
    ];
  }, [router, devices, members]);
  if (!hasPhases || (router.length === 0 && devices.size === 0)) return null;
  const adds = dnsmasqAdds(router);
  const via = viaNames[data.dns.via];
  const siteNames = [...new Set([...router.map((s) => s.site), ...[...devices.values()].flatMap((m) => [...m.keys()])])];
  const ended = run.ended?.reason !== undefined && run.ended.reason !== 'completed';

  return (
    <section className="flex flex-col gap-4">
      <h3 className="text-sm font-semibold">{tx('test-bench', 'phase.dns')}</h3>

      {router.length > 0 && (
        <div className="flex flex-col gap-1.5">
          <span className="text-xs text-muted-foreground">
            {tx('test-bench', 'dns.router.title')}
            {adds !== undefined &&
              upstream !== null &&
              (adds < 0.5
                ? tx('test-bench', 'dnsReport.dnsmasqAddsNothingMeasurableToALookup', { via })
                : tx('test-bench', 'dnsReport.dnsmasqAddsAboutMsToALookup', { via, value: ms(adds) }))}
          </span>
          <DataTable
            label={tx('test-bench', 'dns.router.title')}
            columns={siteColumns}
            rows={router}
            rowKey={(s) => s.site}
            empty={tx('test-bench', 'empty.TheRouterLookedNothingUp')}
            framed={false}
          />
        </div>
      )}

      {devices.size > 0 && (
        <div className="flex flex-col gap-1.5">
          <span className="text-xs text-muted-foreground">{tx('test-bench', 'dns.devices.title')}</span>
          <DataTable
            label={tx('test-bench', 'dnsReport.eachDevicesPageLoads')}
            columns={loadColumns}
            rows={[{ site: null }, ...siteNames.map((site) => ({ site }))]}
            rowKey={(r) => r.site ?? ''}
            empty={tx('test-bench', 'empty.NoDeviceLoadedAPage')}
            framed={false}
            rowProps={typicalRow}
          />
        </div>
      )}

      <ul className="flex max-w-prose list-disc flex-col gap-1 pl-4 text-xs text-muted-foreground">
        <li>{tx('test-bench', 'dns.note.pages')}</li>
        <li>{tx('test-bench', 'dns.note.deviceLookup')}</li>
        <li>{tx('test-bench', 'dns.note.ownDns')}</li>
        <li>
          <T
            ns="test-bench"
            k="dnsReport.theRoutersLookupsEachRoundAMade"
            values={{ value: upstream === 'dnsproxy' ? tx('test-bench', 'dnsReport.toEncryptedDNS') : '' }}
          />
        </li>
        {ended && <li>{tx('test-bench', 'dns.note.ended')}</li>}
      </ul>
    </section>
  );
}
